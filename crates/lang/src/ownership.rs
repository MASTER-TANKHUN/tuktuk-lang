//! Every list belongs to one variable, field or item, so two names never share one. This pass
//! decides how a list, or a text, gets into a new place. It walks each function backwards, so that at every
//! point it knows which variables are still needed:
//!
//! - a variable that nothing needs afterwards hands its list over (`TKind::Move`);
//! - `let row = grid[0]` only looks at the list while `grid` stays the same (`borrowed`);
//! - anything else gets a copy (`TKind::Copy`). A copy of a text is only counted, because texts
//!   never change.

use crate::ast::{Op, Type};
use crate::checker::{Builtin, TExpr, TFunction, TKind, TStmt, TStruct};
use std::collections::{HashMap, HashSet};

/// Whether a value of this type owns memory that a plain copy of its words would share.
pub fn owns(ty: &Type, structs: &[TStruct]) -> bool {
    match ty {
        Type::List(_) | Type::Text => true,
        Type::Struct(name) => {
            let def = structs.iter().find(|s| s.name == *name).expect("the checker knows every struct");
            def.fields.iter().any(|(_, ty)| matches!(ty, Type::List(_) | Type::Text))
        }
        _ => false,
    }
}

pub fn settle(function: &mut TFunction, structs: &[TStruct]) {
    let mut pass = Pass { structs, locals: &function.locals, ..Pass::new() };
    for (local, can_change) in function.var_params.iter().enumerate() {
        if *can_change { pass.returned.insert(local) } else { pass.lent.insert(local) };
    }
    pass.live = pass.returned.clone();
    find_sources(&function.body, &mut pass);
    pass.block(&mut function.body);
    // The candidates that nothing spoiled become borrowed. The rest are variables like any other,
    // and now that this is known, every list can find its way.
    let spoiled = std::mem::take(&mut pass.spoiled);
    function.borrowed = pass.candidates.difference(&spoiled).copied().collect();
    pass.sources.retain(|local, _| pass.lent.contains(local) || !spoiled.contains(local));
    pass.live = pass.returned.clone();
    pass.deciding = false;
    pass.block(&mut function.body);
    pass.drop_early(&mut function.body);
    function.moved = pass.moved;
}

/// A list with `var` can be passed as it is, without a way back to the caller, when the function
/// and whatever it passes the list on to never grow or replace it.
pub fn find_in_place(functions: &mut [TFunction]) {
    for function in functions.iter_mut() {
        let lists = function.var_params.iter().zip(&function.locals);
        function.in_place = lists.map(|(can_change, ty)| *can_change && matches!(ty, Type::List(_))).collect();
    }
    // Start with all of them and take out what is wrong, until nothing is.
    loop {
        let known: Vec<Vec<bool>> = functions.iter().map(|function| function.in_place.clone()).collect();
        for function in functions.iter_mut() {
            let mut moving = Locals::new();
            find_moving(&function.body, &known, &mut moving);
            function.in_place.iter_mut().enumerate().for_each(|(local, stays)| *stays &= !moving.contains(&local));
        }
        if functions.iter().map(|function| &function.in_place).eq(&known) {
            return;
        }
    }
}

/// The variables whose list may get another place in memory in these statements. A parameter that
/// hands its list over always gets another one with `Set`, so that is enough.
fn find_moving(body: &[TStmt], in_place: &[Vec<bool>], moving: &mut Locals) {
    for stmt in body {
        if let TStmt::Set(local, _) = stmt {
            moving.insert(*local);
        }
        let (parts, bodies) = stmt.parts();
        for part in parts {
            part.visit(&mut |expr| {
                let changed = match &expr.kind {
                    TKind::Builtin(Builtin::Push, args) => vec![&args[0]],
                    TKind::Call(function, args) => {
                        let grows = args.iter().zip(&in_place[*function]).filter(|(_, stays)| !**stays);
                        grows.filter_map(|(arg, _)| if let TKind::Var(place) = &arg.kind { Some(&**place) } else { None }).collect()
                    }
                    _ => Vec::new(),
                };
                moving.extend(changed.iter().filter_map(|place| if let TKind::Local(local) = place.kind { Some(local) } else { None }));
            });
        }
        bodies.into_iter().for_each(|body| find_moving(body, in_place, moving));
    }
}

/// Finds each variable that could borrow, with the variables it would borrow from.
fn find_sources(body: &[TStmt], pass: &mut Pass) {
    for stmt in body {
        match stmt {
            TStmt::Let(local, value) if pass.owns(&value.ty) && is_place(value) => {
                let mut roots = Vec::new();
                value.roots(&mut roots);
                pass.sources.insert(*local, roots);
                pass.candidates.insert(*local);
            }
            TStmt::ForEach { local, list, body } => {
                let mut roots = Vec::new();
                list.roots(&mut roots);
                pass.sources.insert(*local, roots);
                pass.lent.insert(*local);
                find_sources(body, pass);
            }
            TStmt::If(_, then, otherwise) => {
                find_sources(then, pass);
                find_sources(otherwise, pass);
            }
            TStmt::While(_, body) | TStmt::ForRange { body, .. } | TStmt::Attempt { failed: body, .. } => find_sources(body, pass),
            _ => {}
        }
    }
}

/// Reading this gives a list or text that stays where it is, instead of a new one. The program
/// itself keeps the texts written in it.
pub fn is_place(expr: &TExpr) -> bool {
    match &expr.kind {
        TKind::Local(_) | TKind::Text(_) => true,
        TKind::Index(base, _) | TKind::Field(base, _) => is_place(base),
        TKind::If(_, then, otherwise) => is_place(then) && is_place(otherwise),
        _ => false,
    }
}

/// A list of ints, floats or bools, which can be written over without a look at what was there.
pub fn is_plain_list(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if matches!(**item, Type::Int | Type::Float | Type::Bool))
}

/// `[]`, `[1, 2]` or `[0; n]` with plain items. It can go where the variable's last list was.
pub fn makes_plain_list(value: &TExpr) -> bool {
    is_plain_list(&value.ty) && matches!(value.kind, TKind::List(_) | TKind::Repeat(..))
}

type Locals = HashSet<usize>;

/// Every variable that a value reads.
fn uses(expr: &TExpr, used: &mut Locals) {
    expr.visit(&mut |part| {
        if let TKind::Local(local) = part.kind {
            used.insert(local);
        }
    });
}

/// Every variable that a statement reads, changes or defines.
fn mentions(stmt: &TStmt, used: &mut Locals) {
    if let TStmt::Let(local, _) | TStmt::Set(local, _) | TStmt::SetField { local, .. } = stmt {
        used.insert(*local);
    }
    let (parts, bodies) = stmt.parts();
    parts.into_iter().for_each(|part| uses(part, used));
    bodies.into_iter().flatten().for_each(|stmt| mentions(stmt, used));
}

/// Every variable that these statements read, and every one they define.
fn body_uses(body: &[TStmt], used: &mut Locals, defined: &mut Locals) {
    for stmt in body {
        match stmt {
            TStmt::Let(local, _) | TStmt::ForEach { local, .. } => _ = defined.insert(*local),
            TStmt::SetField { local, .. } => _ = used.insert(*local),
            _ => {}
        }
        let (parts, bodies) = stmt.parts();
        parts.into_iter().for_each(|part| uses(part, used));
        bodies.into_iter().for_each(|body| body_uses(body, used, defined));
    }
}

struct Pass<'a> {
    structs: &'a [TStruct],
    locals: &'a [Type],
    /// The first walk only finds which candidates can't borrow. The second changes the tree.
    deciding: bool,
    /// Variables that never own their list.
    lent: Locals,
    /// Parameters whose last value goes back to the caller.
    returned: Locals,
    candidates: Locals,
    spoiled: Locals,
    /// What each borrowing variable looks into.
    sources: HashMap<usize, Vec<usize>>,
    moved: Locals,
    /// Needed after the current point.
    live: Locals,
    /// What is needed after `continue` and after `break`, innermost loop last.
    loops: Vec<(Locals, Locals)>,
}

impl Pass<'_> {
    fn new() -> Self {
        Pass {
            structs: &[],
            locals: &[],
            deciding: true,
            lent: Locals::new(),
            returned: Locals::new(),
            candidates: Locals::new(),
            spoiled: Locals::new(),
            sources: HashMap::new(),
            moved: Locals::new(),
            live: Locals::new(),
            loops: Vec::new(),
        }
    }

    fn owns(&self, ty: &Type) -> bool {
        owns(ty, self.structs)
    }

    /// Whether `local` is `root`, or looks into it, possibly through other variables.
    fn reaches(&self, local: usize, root: usize) -> bool {
        local == root || self.sources.get(&local).is_some_and(|from| from.iter().any(|&next| self.reaches(next, root)))
    }

    fn is_needed(&self, root: usize) -> bool {
        self.live.iter().any(|&local| self.reaches(local, root))
    }

    /// Holds on to whatever this value is read from.
    fn hold(&mut self, expr: &TExpr) {
        let mut roots = Vec::new();
        expr.roots(&mut roots);
        self.live.extend(roots.into_iter().filter(|&local| owns(&self.locals[local], self.structs)));
    }

    /// `root` changes here. Anything needed later that looks into it has to keep its own copy,
    /// and a variable that changes itself can't be borrowing.
    fn change(&mut self, root: usize) {
        let looking: Vec<usize> = self.live.iter().copied().filter(|&l| l != root && self.reaches(l, root)).collect();
        self.spoiled.extend(looking);
        self.spoiled.insert(root);
    }

    fn change_place(&mut self, place: &TExpr) {
        let mut roots = Vec::new();
        place.roots(&mut roots);
        roots.into_iter().for_each(|root| self.change(root));
    }

    /// Ends each list and text after the last statement that uses it, instead of with its block. A
    /// program that works in steps then needs the memory of one step at a time. A list that gets
    /// replaced ends before the new one is made, unless that one is made from it.
    fn drop_early(&mut self, body: &mut Vec<TStmt>) {
        let mut last = HashMap::new();
        let mut ends = Vec::new();
        for (i, stmt) in body.iter_mut().enumerate() {
            let mut used = Locals::new();
            mentions(stmt, &mut used);
            for local in used {
                self.owners(local, &mut |owner| _ = last.insert(owner, i));
            }
            match stmt {
                TStmt::If(_, then, otherwise) => {
                    self.drop_early(then);
                    self.drop_early(otherwise);
                }
                TStmt::While(_, body)
                | TStmt::ForRange { body, .. }
                | TStmt::ForEach { body, .. }
                | TStmt::Attempt { failed: body, .. } => self.drop_early(body),
                TStmt::Set(local, value) if matches!(value.ty, Type::List(_)) && !makes_plain_list(value) => {
                    let (mut used, mut needed) = (Locals::new(), false);
                    // A `try` may end the function before there is a new list, and the caller of a
                    // function with `var` still wants the old one then.
                    value.visit(&mut |part| needed |= matches!(part.kind, TKind::Try(_)));
                    uses(value, &mut used);
                    used.into_iter().for_each(|other| self.owners(other, &mut |owner| needed |= owner == *local));
                    if !needed {
                        self.moved.insert(*local);
                        ends.push((i, TStmt::Empty(*local)));
                    }
                }
                _ => {}
            }
        }
        let end = body.len();
        let here = body.iter().filter_map(|stmt| match if let TStmt::Attempt { then, .. } = stmt { then } else { stmt } {
            TStmt::Let(local, value) => Some((*local, &value.ty)),
            _ => None,
        });
        let owning = here.filter(|(local, ty)| self.owns(ty) && !self.sources.contains_key(local));
        ends.extend(owning.map(|(local, _)| (last[&local] + 1, TStmt::Drop(local))).filter(|(at, _)| *at < end));
        ends.sort_by_key(|(at, _)| *at);
        for (at, stmt) in ends.into_iter().rev() {
            body.insert(at, stmt);
        }
    }

    /// `local`, and every variable it looks into.
    fn owners(&self, local: usize, see: &mut impl FnMut(usize)) {
        see(local);
        for &root in self.sources.get(&local).into_iter().flatten() {
            self.owners(root, see);
        }
    }

    // ---- statements, last one first

    fn block(&mut self, body: &mut [TStmt]) {
        body.iter_mut().rev().for_each(|stmt| self.statement(stmt));
    }

    fn statement(&mut self, stmt: &mut TStmt) {
        match stmt {
            TStmt::Let(local, value) => {
                self.live.remove(local);
                // A borrowed list needs a copy to be stored or returned. When nothing needs the old
                // name any more, the new one can have the list itself.
                if self.deciding && self.sources.contains_key(local) && self.hands_over(value) {
                    self.spoiled.insert(*local);
                }
                if self.sources.contains_key(local) { self.look(value) } else { self.take(value) }
            }
            TStmt::Set(local, value) => {
                self.change(*local);
                self.live.remove(local);
                self.take(value);
            }
            TStmt::SetField { local, value, .. } => {
                self.change(*local);
                self.take(value);
            }
            TStmt::SetItem { list, index, op, value, .. } => {
                self.change_place(list);
                self.hold(list);
                if op.is_some() { self.look(value) } else { self.take(value) }
                self.look(index);
                self.look(list);
            }
            TStmt::Expr(value) => self.look(value),
            TStmt::If(condition, then, otherwise) => {
                let after = self.live.clone();
                self.block(otherwise);
                let other = std::mem::replace(&mut self.live, after);
                self.block(then);
                self.live.extend(other);
                self.look(condition);
            }
            TStmt::While(condition, body) => {
                let mut used = Locals::new();
                uses(condition, &mut used);
                self.round(body, used);
                self.look(condition);
            }
            TStmt::ForRange { from, to, step, body, .. } => {
                self.round(body, Locals::new());
                step.iter_mut().for_each(|step| self.look(step));
                self.look(to);
                self.look(from);
            }
            TStmt::ForEach { local, list, body } => {
                let mut used = Locals::new();
                uses(list, &mut used);
                self.round(body, used);
                self.live.remove(local);
                self.look(list);
            }
            TStmt::Return(value) => {
                self.live = self.returned.clone();
                value.iter_mut().for_each(|value| self.take(value));
            }
            TStmt::Fail(error) => {
                self.live = self.returned.clone();
                self.take(error);
            }
            TStmt::Attempt { call, then, failed } => {
                let after = self.live.clone();
                self.block(failed);
                let other = std::mem::replace(&mut self.live, after);
                self.statement(then);
                self.live.extend(other);
                self.look(call);
            }
            TStmt::Break => self.live = self.loops.last().expect("the checker requires a loop").1.clone(),
            TStmt::Continue => self.live = self.loops.last().expect("the checker requires a loop").0.clone(),
            TStmt::Drop(_) | TStmt::Empty(_) => unreachable!("only this pass adds them, at the end"),
        }
    }

    /// A loop body. Whatever it uses is needed again in the next round, except the variables it
    /// defines itself.
    fn round(&mut self, body: &mut [TStmt], mut again: Locals) {
        let after = self.live.clone();
        let mut defined = Locals::new();
        body_uses(body, &mut again, &mut defined);
        again.retain(|&local| !defined.contains(&local) && self.owns(&self.locals[local]));
        again.extend(&after);
        self.live = again.clone();
        self.loops.push((again, after.clone()));
        self.block(body);
        self.loops.pop();
        self.live.extend(after);
    }

    // ---- values, last part first

    /// The variable that can give this value away, because it is its own or a field of it, and
    /// nothing needs it afterwards.
    fn giver(&self, expr: &TExpr) -> Option<usize> {
        let whole = match &expr.kind {
            TKind::Local(local) => *local,
            TKind::Field(base, _) if let TKind::Local(local) = base.kind => local,
            _ => return None,
        };
        let owned = !self.lent.contains(&whole) && !self.sources.contains_key(&whole);
        (owned && !self.is_needed(whole)).then_some(whole)
    }

    fn hands_over(&self, expr: &TExpr) -> bool {
        match &expr.kind {
            TKind::If(_, then, otherwise) => self.hands_over(then) && self.hands_over(otherwise),
            _ => self.giver(expr).is_some(),
        }
    }

    /// This value goes into a place of its own.
    fn take(&mut self, expr: &mut TExpr) {
        if !self.owns(&expr.ty) {
            return self.look(expr);
        }
        if let TKind::If(condition, then, otherwise) = &mut expr.kind {
            let after = self.live.clone();
            self.take(otherwise);
            let other = std::mem::replace(&mut self.live, after);
            self.take(then);
            self.live.extend(other);
            return self.look(condition);
        }
        if !is_place(expr) {
            return self.look(expr);
        }
        let moves = self.giver(expr);
        self.moved.extend(moves);
        self.look(expr);
        self.wrap(expr, if moves.is_some() { TKind::Move } else { TKind::Copy });
    }

    fn wrap(&self, expr: &mut TExpr, kind: fn(Box<TExpr>) -> TKind) {
        if !self.deciding {
            let inner = std::mem::replace(&mut expr.kind, TKind::Int(0));
            let inner = TExpr { ty: expr.ty.clone(), kind: inner, line: expr.line };
            expr.kind = kind(Box::new(inner));
        }
    }

    /// This value is only read. Where one part is held while a later part runs, `hold` comes first.
    fn look(&mut self, expr: &mut TExpr) {
        let plain = !self.owns(&expr.ty);
        match &mut expr.kind {
            TKind::Int(_) | TKind::Float(_) | TKind::Bool(_) | TKind::Text(_) | TKind::Given => {}
            TKind::Try(call) => {
                // The function may end here.
                self.live.extend(&self.returned);
                self.look(call);
            }
            TKind::Else(call, other) => {
                // The call gives a new value, so the other one has to be new as well.
                self.take(other);
                self.look(call);
            }
            TKind::Local(local) => {
                if owns(&self.locals[*local], self.structs) {
                    self.live.insert(*local);
                }
            }
            TKind::Field(base, _) => match &mut base.kind {
                // Only the number is read, so the item needs no copy even if its list goes away.
                TKind::Index(list, index) if plain => {
                    self.hold(list);
                    self.look(index);
                    self.look(list);
                }
                _ => self.look(base),
            },
            TKind::Negate(inner) | TKind::Not(inner) | TKind::Var(inner) => self.look(inner),
            // A text takes the next part over the end of its own memory when it can.
            TKind::Binary(Op::Add, left, right) if !plain => {
                self.look(right);
                self.take(left);
            }
            TKind::Binary(_, left, right) => {
                self.hold(left);
                self.look(right);
                self.look(left);
            }
            TKind::Index(list, index) => {
                self.hold(list);
                self.look(index);
                self.look(list);
                // The item would be gone together with a list that nobody keeps.
                if !is_place(list) && !plain {
                    self.wrap(expr, TKind::Copy);
                }
            }
            TKind::Call(_, args) => {
                args.iter().for_each(|arg| self.hold(arg));
                for arg in args.iter() {
                    if let TKind::Var(place) = &arg.kind {
                        self.change_place(place);
                        self.hold(place);
                    }
                }
                args.iter_mut().rev().for_each(|arg| self.look(arg));
            }
            TKind::Builtin(builtin, args) => {
                if matches!(builtin, Builtin::Push | Builtin::Pop | Builtin::Swap) {
                    self.change_place(&args[0]);
                }
                args.iter().take(1).for_each(|arg| self.hold(arg));
                for (i, arg) in args.iter_mut().enumerate().rev() {
                    if *builtin == Builtin::Push && i == 1 { self.take(arg) } else { self.look(arg) }
                }
            }
            TKind::Construct(values) => values.iter_mut().rev().for_each(|(_, value)| self.take(value)),
            TKind::List(items) => items.iter_mut().rev().for_each(|item| self.take(item)),
            TKind::Repeat(value, count) => {
                self.hold(value);
                self.look(count);
                self.look(value);
            }
            TKind::If(condition, then, otherwise) => {
                // Both sides stay where they are, or neither does.
                if owns(&then.ty, self.structs) && !(is_place(then) && is_place(otherwise)) {
                    return self.take(expr);
                }
                self.look(otherwise);
                self.look(then);
                self.look(condition);
            }
            TKind::Copy(_) | TKind::Move(_) => unreachable!("only this pass adds them, once"),
        }
    }
}
