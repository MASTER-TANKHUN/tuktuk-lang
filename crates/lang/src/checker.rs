//! Finds every name and type before anything runs, and turns the syntax tree into a typed
//! tree that code generation can trust.

use crate::ast::*;
use crate::error::{Error, Lines};
use std::collections::{HashMap, HashSet};

pub struct TProgram {
    pub structs: Vec<TStruct>,
    pub functions: Vec<TFunction>,
    /// Index of the function made from the statements outside any function.
    pub main: usize,
}

/// The fields in the order they were written, which is also their order in memory.
pub struct TStruct {
    pub name: String,
    pub fields: Vec<(String, Type)>,
}

pub struct TFunction {
    /// Parameters come first.
    pub locals: Vec<Type>,
    pub params: usize,
    pub returns: Type,
    pub body: Vec<TStmt>,
    /// For each parameter, whether it has `var`.
    pub var_params: Vec<bool>,
    /// Local IDs with a single loop-local definition and no escaping uses.
    pub scratch: HashSet<usize>,
    /// Locals that only look at a list some other variable owns (see `ownership`).
    pub borrowed: HashSet<usize>,
    /// Locals that hand their list over somewhere, so it may be gone when they end.
    pub moved: HashSet<usize>,
    pub line: u32,
}

pub enum TStmt {
    /// The definition of a variable. `Set` changes one that is there already.
    Let(usize, TExpr),
    Set(usize, TExpr),
    SetField { local: usize, field: usize, value: TExpr },
    /// `field`: only that field of the item changes.
    SetItem { list: TExpr, index: TExpr, field: Option<usize>, op: Option<Op>, value: TExpr, line: u32 },
    Expr(TExpr),
    If(TExpr, Vec<TStmt>, Vec<TStmt>),
    While(TExpr, Vec<TStmt>),
    ForRange { local: usize, from: TExpr, to: TExpr, step: Option<TExpr>, reverse: bool, body: Vec<TStmt> },
    ForEach { local: usize, list: TExpr, body: Vec<TStmt> },
    Return(Option<TExpr>),
    Break,
    Continue,
}

pub struct TExpr {
    pub ty: Type,
    pub kind: TKind,
    pub line: u32,
}

pub enum TKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Local(usize),
    Negate(Box<TExpr>),
    Not(Box<TExpr>),
    Binary(Op, Box<TExpr>, Box<TExpr>),
    Call(usize, Vec<TExpr>),
    Builtin(Builtin, Vec<TExpr>),
    Index(Box<TExpr>, Box<TExpr>),
    Field(Box<TExpr>, usize),
    /// Each value with the index of its field, in the order they were written.
    Construct(Vec<(usize, TExpr)>),
    List(Vec<TExpr>),
    Repeat(Box<TExpr>, Box<TExpr>),
    If(Box<TExpr>, Box<TExpr>, Box<TExpr>),
    /// An argument for a `var` parameter: always a place that can change.
    Var(Box<TExpr>),
    /// Added by `ownership`: a list taken from a place that keeps its own, so it needs a copy.
    Copy(Box<TExpr>),
    /// Added by `ownership`: a variable, or a field of one, that nothing uses afterwards.
    Move(Box<TExpr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Builtin {
    Print,
    Str,
    Len,
    Push,
    Pop,
    Swap,
    Min,
    Max,
    Abs,
    Int,
    Float,
    Sqrt,
    Clock,
}

/// Name, meaning, and how to call it.
pub const BUILTINS: [(&str, Builtin, &str); 13] = [
    ("print", Builtin::Print, "print(value)"),
    ("str", Builtin::Str, "str(value) -> text"),
    ("len", Builtin::Len, "len(list or text) -> int"),
    ("push", Builtin::Push, "push(list, value)"),
    ("pop", Builtin::Pop, "pop(list) -> the last item"),
    ("swap", Builtin::Swap, "swap(list, index, index)"),
    ("min", Builtin::Min, "min(a, b) -> the lower number"),
    ("max", Builtin::Max, "max(a, b) -> the higher number"),
    ("abs", Builtin::Abs, "abs(number) -> the number without its sign"),
    ("int", Builtin::Int, "int(float) -> int"),
    ("float", Builtin::Float, "float(int) -> float"),
    ("sqrt", Builtin::Sqrt, "sqrt(float) -> float"),
    ("clock", Builtin::Clock, "clock() -> float"),
];

/// Far more than anyone writes. Cranelift stops at 65,535 values that live through a loop, and a
/// `for` loop adds a hidden one. A struct counts once for each field.
const MAX_LOCALS: usize = 10_000;

type Result<T> = std::result::Result<T, Error>;

/// Reports every mistake it can, in the order of the source.
pub fn check(program: &Program, source: &str) -> std::result::Result<TProgram, Vec<Error>> {
    let mut errors = Vec::new();
    let mut signatures = HashMap::new();
    for (index, function) in program.functions.iter().enumerate() {
        let name = function.name.as_str();
        if BUILTINS.iter().any(|(builtin, ..)| *builtin == name) {
            let error = Error::new("already-defined", &function.span, format!("`{name}` is already a built-in function"));
            errors.push(error.hint("pick another name for this function"));
        }
        if signatures.insert(name, (index, function)).is_some() {
            let error = Error::new("already-defined", &function.span, format!("the function `{name}` is already defined"));
            errors.push(error.hint("pick another name for one of them"));
        }
    }

    let mut structs = HashMap::new();
    for def in &program.structs {
        let name = def.name.as_str();
        if structs.contains_key(name) || signatures.contains_key(name) || BUILTINS.iter().any(|(b, ..)| *b == name) {
            let error = Error::new("already-defined", &def.span, format!("`{name}` is already defined"));
            errors.push(error.hint("pick another name for one of them"));
            continue;
        }
        let mut seen = HashSet::new();
        for field in &def.fields {
            if !seen.insert(field.name.as_str()) {
                let message = format!("`{name}` already has a field `{}`", field.name);
                errors.push(Error::new("already-defined", &field.span, message).hint("pick another name for one of them"));
            }
            if let Type::Struct(inner) = &field.ty {
                let message = format!("a struct can't hold the struct `{inner}` directly");
                let hint = format!("copy the fields of `{inner}` into `{name}`, or hold a list such as `[{inner}]`");
                errors.push(Error::new("nested-struct", &field.span, message).hint(hint));
            }
        }
        structs.insert(name, def);
    }

    let top_level = program.main.iter().filter_map(|s| match &s.kind {
        StmtKind::Define { name, can_change, value, .. } => Some((name.as_str(), !can_change && is_literal(value))),
        _ => None,
    });
    let top_level: HashMap<&str, bool> = top_level.collect();

    let lines = Lines::of(source);
    let new = |returns: Option<Type>, consts| Checker {
        lines: &lines,
        consts,
        structs: &structs,
        words: 0,
        signatures: &signatures,
        top_level: &top_level,
        returns,
        locals: Vec::new(),
        scopes: vec![HashMap::new()],
        loops: 0,
        scratch: HashSet::new(),
        calls_user: false,
        looping: Vec::new(),
        errors: Vec::new(),
    };
    let no_consts = HashMap::new();
    let mut consts = HashMap::new();
    for constant in &program.consts {
        let name = constant.name.as_str();
        let checked = if consts.contains_key(name) {
            let error = Error::new("already-defined", &constant.span, format!("the const `{name}` is already defined"));
            Err(error.hint("pick another name for one of them"))
        } else if !is_literal(&constant.value) {
            Err(Error::new("const-value", &constant.value.span, "a const holds one value written out, not a calculation"))
        } else {
            new(None, &no_consts).constant(constant)
        };
        consts.insert(name, checked.is_ok().then_some(constant));
        errors.extend(checked.err());
    }

    let mut functions = Vec::new();
    for function in &program.functions {
        let (function, mut found) = new(Some(function.returns.clone()), &consts).function(function);
        functions.push(function);
        errors.append(&mut found);
    }
    let mut main = new(None, &consts);
    let body = main.statements(&program.main);
    errors.append(&mut main.errors);
    if !errors.is_empty() {
        for error in &mut errors {
            error.line = Some(lines.line(error.span.start));
        }
        errors.sort_by_key(|e| e.span.start);
        return Err(errors);
    }
    functions.push(TFunction {
        locals: main.locals,
        params: 0,
        returns: Type::Nothing,
        body,
        var_params: Vec::new(),
        scratch: main.scratch,
        borrowed: HashSet::new(),
        moved: HashSet::new(),
        line: 1,
    });
    let fields = |def: &StructDef| def.fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect();
    let structs: Vec<TStruct> = program.structs.iter().map(|def| TStruct { name: def.name.clone(), fields: fields(def) }).collect();
    functions.iter_mut().for_each(|function| crate::ownership::settle(function, &structs));
    Ok(TProgram { structs, main: functions.len() - 1, functions })
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Let,
    Var,
    Param,
    Loop,
}

struct Checker<'a> {
    lines: &'a Lines,
    /// `None` for a const with a mistake.
    consts: &'a HashMap<&'a str, Option<&'a Const>>,
    structs: &'a HashMap<&'a str, &'a StructDef>,
    /// Machine values the locals need so far.
    words: usize,
    signatures: &'a HashMap<&'a str, (usize, &'a Function)>,
    /// Variables outside any function, and whether each could be a `const`.
    top_level: &'a HashMap<&'a str, bool>,
    /// `None` outside any function.
    returns: Option<Type>,
    locals: Vec<Type>,
    /// `None` for a name whose definition has a mistake. Using it isn't a second mistake.
    scopes: Vec<HashMap<String, Option<(usize, Origin)>>>,
    loops: u32,
    scratch: HashSet<usize>,
    calls_user: bool,
    /// The variables that the loops around this place go through.
    looping: Vec<usize>,
    errors: Vec<Error>,
}

impl<'a> Checker<'a> {
    fn function(mut self, function: &Function) -> (TFunction, Vec<Error>) {
        for param in &function.params {
            let origin = if param.can_change { Origin::Var } else { Origin::Param };
            if let Err(error) = self.define(&param.name, param.ty.clone(), origin, &param.span) {
                self.errors.push(error);
            }
        }
        // The body shares the parameters' scope, so `let` can't silently hide a parameter.
        let body = self.statements(&function.body);
        if self.errors.is_empty() && function.returns != Type::Nothing && !always_returns(&body) {
            let message = format!("`{}` can end without returning a value", function.name);
            let hint = format!("every path needs a `return` with a value of type {}", function.returns);
            self.errors.push(Error::new("missing-return", &function.span, message).hint(hint));
        }
        let checked = TFunction {
            locals: self.locals,
            params: function.params.len(),
            var_params: function.params.iter().map(|param| param.can_change).collect(),
            returns: function.returns.clone(),
            // A shared site cannot have two active invocations. Only leaf
            // functions and the non-callable top level satisfy this proof.
            scratch: if self.calls_user { HashSet::new() } else { self.scratch },
            borrowed: HashSet::new(),
            moved: HashSet::new(),
            body,
            line: self.lines.line(function.span.start),
        };
        (checked, self.errors)
    }

    // ---- names

    fn new_local(&mut self, ty: Type) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    fn define(&mut self, name: &str, ty: Type, origin: Origin, span: &Span) -> Result<usize> {
        let before = self.words;
        self.words += match &ty {
            Type::Struct(name) => self.structs.get(name.as_str()).map_or(1, |def| def.fields.len()),
            _ => 1,
        };
        let index = self.new_local(ty);
        if before <= MAX_LOCALS && self.words > MAX_LOCALS {
            let message = format!("more than {MAX_LOCALS} variables in one function");
            return Err(Error::new("too-complex", span, message).hint("keep many values in a list, or use more functions"));
        }
        let scope = self.scopes.last_mut().expect("there is always a scope");
        if self.consts.contains_key(name) {
            scope.insert(name.to_string(), None);
            return Err(Error::new("already-defined", span, format!("`{name}` is already a const"))
                .hint("pick another name for this variable"));
        }
        if scope.contains_key(name) {
            // Nobody knows which of the two was meant, so later uses aren't judged.
            scope.insert(name.to_string(), None);
            return Err(Error::new("already-defined", span, format!("`{name}` is already defined here"))
                .hint(format!("pick another name, or change it with `{name} = ...`")));
        }
        scope.insert(name.to_string(), Some((index, origin)));
        Ok(index)
    }

    fn find(&self, name: &str, span: &Span) -> Result<(usize, Origin)> {
        if let Some(found) = self.scopes.iter().rev().find_map(|scope| scope.get(name)) {
            return found.ok_or_else(Error::echo);
        }
        let error = Error::new("unknown-name", span, format!("`{name}` isn't defined"));
        if self.returns.is_some() && let Some(&could_be_const) = self.top_level.get(name) {
            let error = Error::new("outside-variable", span, format!("functions can't see `{name}`, it is outside them"));
            return Err(error.hint(if could_be_const {
                format!("define it with `const {name}` instead of `let {name}`, or pass it as a parameter")
            } else {
                format!("pass `{name}` as a parameter")
            }));
        }
        let known = self.scopes.iter().flat_map(|scope| scope.keys().map(String::as_str)).chain(self.consts.keys().copied());
        Err(suggest(error, name, known))
    }

    /// The const with this name. A variable that wrongly took the name comes first, so that its
    /// uses aren't judged.
    fn find_const(&self, name: &str) -> Option<Result<&'a Const>> {
        if self.scopes.iter().any(|scope| scope.contains_key(name)) {
            return None;
        }
        self.consts.get(name).map(|constant| constant.ok_or_else(Error::echo))
    }

    fn constant(&mut self, constant: &Const) -> Result<TExpr> {
        match &constant.ty {
            Some(ty) => self.value_of(&constant.value, ty),
            None => self.value(&constant.value, None),
        }
    }

    fn scoped<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scopes.push(HashMap::new());
        let result = work(self);
        self.scopes.pop();
        result
    }

    // ---- statements

    /// Checks every statement, so that one run finds all the mistakes.
    fn statements(&mut self, statements: &[Stmt]) -> Vec<TStmt> {
        let mut checked = Vec::new();
        for stmt in statements {
            match self.statement(stmt) {
                Ok(stmt) => {
                    // No intervening effects: an adjacent update of the same
                    // constant local may replace the previous assignment.
                    if let Some(TStmt::Let(id, last) | TStmt::Set(id, last)) = checked.last_mut()
                        && let TKind::Int(n) = last.kind
                        && let TStmt::Set(next, rhs) = &stmt
                        && id == next
                        && let Some(folded) = const_update(rhs, *id, n)
                    {
                        last.kind = TKind::Int(folded);
                        last.line = rhs.line;
                        continue;
                    }
                    checked.push(stmt);
                }
                Err(error) => {
                    if let StmtKind::Define { name, .. } = &stmt.kind {
                        self.scopes.last_mut().expect("there is always a scope").insert(name.clone(), None);
                    }
                    if !error.is_echo() {
                        self.errors.push(error);
                    }
                }
            }
        }
        checked
    }

    fn block(&mut self, statements: &[Stmt]) -> Vec<TStmt> {
        self.scopes.push(HashMap::new());
        let checked = self.statements(statements);
        self.scopes.pop();
        checked
    }

    fn loop_body(&mut self, statements: &[Stmt]) -> Vec<TStmt> {
        self.loops += 1;
        let body = self.block(statements);
        self.loops -= 1;
        body
    }

    fn condition(&mut self, expr: &Expr) -> Result<TExpr> {
        self.value_of(expr, &Type::Bool)
    }

    fn statement(&mut self, stmt: &Stmt) -> Result<TStmt> {
        changes_once(&stmt.kind)?;
        Ok(match &stmt.kind {
            StmtKind::Define { name, can_change, ty, value } => {
                let value = match ty {
                    Some(ty) => self.value_of(value, ty)?,
                    None => self.value(value, None)?,
                };
                let origin = if *can_change { Origin::Var } else { Origin::Let };
                let id = self.define(name, value.ty.clone(), origin, &stmt.span)?;
                if self.loops > 0
                    && let TKind::Repeat(item, _) = &value.kind
                    && matches!(item.ty, Type::Int | Type::Float | Type::Bool)
                {
                    self.scratch.insert(id);
                }
                TStmt::Let(id, value)
            }
            StmtKind::Assign { target, op, value } => self.assign(target, *op, value)?,
            StmtKind::Expr(expr) => {
                let checked = self.expr(expr, None)?;
                if !matches!(expr.kind, ExprKind::Call(..)) {
                    let error = Error::new("unused-value", &stmt.span, "this value isn't used");
                    return Err(match expr.kind {
                        ExprKind::Binary(Op::Equal, ..) => error.hint("use a single `=` to change a variable"),
                        _ => error.hint("store it with `let`, or show it with `print(...)`"),
                    });
                }
                TStmt::Expr(checked)
            }
            StmtKind::If { condition, then, otherwise } => {
                TStmt::If(self.condition(condition)?, self.block(then), self.block(otherwise))
            }
            StmtKind::While { condition, body } => TStmt::While(self.condition(condition)?, self.loop_body(body)),
            StmtKind::ForRange { name, from, to, step, reverse, body } => {
                let from = self.value_of(from, &Type::Int)?;
                let to = self.value_of(to, &Type::Int)?;
                let step = step.as_ref().map(|step| self.value_of(step, &Type::Int)).transpose()?;
                self.scoped(|c| {
                    let local = c.define(name, Type::Int, Origin::Loop, &stmt.span)?;
                    Ok(TStmt::ForRange { local, from, to, step, reverse: *reverse, body: c.loop_body(body) })
                })?
            }
            StmtKind::ForEach { name, list, body } => {
                let checked = self.transient_value(list, None)?;
                let Type::List(item) = checked.ty.clone() else {
                    return Err(Error::new("not-a-list", &list.span, format!("`for` can't go through {}", checked.ty))
                        .hint("use a list, or a range such as `0..10`"));
                };
                self.scoped(|c| {
                    let local = c.define(name, *item, Origin::Loop, &stmt.span)?;
                    let outer = c.looping.len();
                    checked.roots(&mut c.looping);
                    let body = c.loop_body(body);
                    c.looping.truncate(outer);
                    Ok(TStmt::ForEach { local, list: checked, body })
                })?
            }
            StmtKind::Return(value) => {
                let Some(returns) = self.returns.clone() else {
                    return Err(Error::new("return-outside", &stmt.span, "`return` only works inside a function"));
                };
                match value {
                    Some(value) if returns == Type::Nothing => {
                        return Err(Error::new("unexpected-return", &value.span, "this function doesn't return a value")
                            .hint("add the type after the parameters, for example `-> int`"));
                    }
                    Some(value) => TStmt::Return(Some(self.value_of(value, &returns)?)),
                    None if returns == Type::Nothing => TStmt::Return(None),
                    None => {
                        let message = format!("this function must return a value of type {returns}");
                        return Err(Error::new("empty-return", &stmt.span, message));
                    }
                }
            }
            StmtKind::Break | StmtKind::Continue if self.loops == 0 => {
                return Err(Error::new("outside-loop", &stmt.span, "this only works inside a loop"));
            }
            StmtKind::Break => TStmt::Break,
            StmtKind::Continue => TStmt::Continue,
        })
    }

    fn assign(&mut self, target: &Expr, op: Option<Op>, value: &Expr) -> Result<TStmt> {
        let line = self.line(target);
        let whole = target.span.start..value.span.end;
        match &target.kind {
            ExprKind::Name(name) => {
                let local = self.changeable(name, &target.span)?;
                // A buffer belongs to one list for good.
                self.scratch.remove(&local);
                let ty = self.locals[local].clone();
                let value = match op {
                    None => self.value_of(value, &ty)?,
                    Some(op) => {
                        let current = TExpr { ty: ty.clone(), kind: TKind::Local(local), line };
                        let right = self.value(value, Some(&ty))?;
                        self.binary(op, current, right, &whole)?
                    }
                };
                Ok(TStmt::Set(local, value))
            }
            ExprKind::Field(base, name) => {
                if let ExprKind::Name(variable) = &base.kind {
                    let local = self.changeable(variable, &base.span)?;
                    let whole_struct = TExpr { ty: self.locals[local].clone(), kind: TKind::Local(local), line };
                    let (field, ty) = self.field(&whole_struct.ty, name, &target.span)?;
                    let value = match op {
                        None => self.value_of(value, &ty)?,
                        Some(op) => {
                            let current = TExpr { ty: ty.clone(), kind: TKind::Field(Box::new(whole_struct), field), line };
                            let right = self.value(value, Some(&ty))?;
                            self.binary(op, current, right, &whole)?
                        }
                    };
                    return Ok(TStmt::SetField { local, field, value });
                }
                let ExprKind::Index(list, index) = &base.kind else {
                    return Err(Error::new("bad-target", &target.span, "only a field of a variable or of a list item can be changed")
                        .hint("store the struct with `var` first"));
                };
                self.place(list)?;
                let (list, index, item) = self.item(list, index)?;
                let (field, ty) = self.field(&item, name, &target.span)?;
                let value = self.item_value(op, value, ty, line, &whole)?;
                Ok(TStmt::SetItem { list, index, field: Some(field), op, value, line })
            }
            ExprKind::Index(list, index) => {
                self.place(list)?;
                let (list, index, item) = self.item(list, index)?;
                let value = self.item_value(op, value, item, line, &whole)?;
                Ok(TStmt::SetItem { list, index, field: None, op, value, line })
            }
            _ => unreachable!("the parser only accepts names, items and fields here"),
        }
    }

    /// The value written into a list item. With `op`, only its type matters: code generation
    /// loads the current item itself.
    fn item_value(&mut self, op: Option<Op>, value: &Expr, item: Type, line: u32, whole: &Span) -> Result<TExpr> {
        Ok(match op {
            None => self.value_of(value, &item)?,
            Some(op) => {
                let right = self.value(value, Some(&item))?;
                let current = TExpr { ty: item, kind: TKind::Local(usize::MAX), line };
                match self.binary(op, current, right, whole)?.kind {
                    TKind::Binary(_, _, right) => *right,
                    _ => unreachable!("`binary` always builds a Binary"),
                }
            }
        })
    }

    /// Makes sure that this can change, and gives the variable it belongs to.
    fn place(&self, target: &Expr) -> Result<usize> {
        match &target.kind {
            ExprKind::Name(name) => self.changeable(name, &target.span),
            ExprKind::Index(base, _) | ExprKind::Field(base, _) => self.place(base),
            _ => Err(Error::new("bad-target", &target.span, "this value has no name, so the change would be lost")
                .hint("store it with `var` first")),
        }
    }

    /// The local behind a name that is about to change.
    fn changeable(&self, name: &str, span: &Span) -> Result<usize> {
        if let Some(constant) = self.find_const(name) {
            constant?;
            return Err(Error::new("cannot-change", span, format!("`{name}` is a const, it can't be changed"))
                .hint("use a `var` with another name"));
        }
        let (local, origin) = self.find(name, span)?;
        if origin != Origin::Var {
            return Err(Error::new("cannot-change", span, format!("`{name}` can't be changed")).hint(match origin {
                Origin::Let => format!("define it with `var {name}` instead of `let {name}`"),
                Origin::Param => format!("write `var {name}` in the parameters to change the caller's value, or copy it first: `var other = {name}`"),
                _ => format!("copy it first: `var other = {name}`"),
            }));
        }
        if self.looping.contains(&local) {
            let message = format!("`{name}` can't change while a `for` goes through it");
            return Err(Error::new("changed-in-loop", span, message));
        }
        Ok(local)
    }

    /// Which field `name` is, and its type.
    fn field(&self, ty: &Type, name: &str, span: &Span) -> Result<(usize, Type)> {
        let Type::Struct(struct_name) = ty else {
            let error = Error::new("unknown-field", span, format!("{ty} has no fields"));
            return Err(match ty {
                Type::List(_) => error.hint(format!("pick an item first, for example `items[0].{name}`")),
                _ => error.hint("only a struct has fields"),
            });
        };
        let def = self.structs[struct_name.as_str()];
        match def.fields.iter().position(|field| field.name == name) {
            Some(index) => Ok((index, def.fields[index].ty.clone())),
            None => {
                let error = Error::new("unknown-field", span, format!("`{struct_name}` has no field `{name}`"));
                Err(suggest(error, name, def.fields.iter().map(|field| field.name.as_str())))
            }
        }
    }

    // ---- expressions

    fn line(&self, expr: &Expr) -> u32 {
        self.lines.line(expr.span.start)
    }

    /// An expression that must have exactly this type.
    fn value_of(&mut self, expr: &Expr, want: &Type) -> Result<TExpr> {
        let value = self.value(expr, Some(want))?;
        if value.ty == *want {
            return Ok(value);
        }
        let error = Error::new("type-mismatch", &expr.span, format!("expected {want}, but this is {}", value.ty));
        Err(match (&expr.kind, want) {
            // `float(1 / 2)` would be 0.0, so don't suggest converting the result.
            (ExprKind::Binary(Op::Div, ..), Type::Float) if value.ty == Type::Int => {
                error.hint("`/` between ints drops the remainder; make one side a float, for example `1.0 / 2`")
            }
            _ => convert_hint(error, &value.ty, want),
        })
    }

    /// An expression that has a value. `want` is only a wish: it lets a lone `3` become a float
    /// and gives `[]` a type. It never reaches the two sides of an operator, where it would turn
    /// `1 / 2` into another calculation.
    fn value(&mut self, expr: &Expr, want: Option<&Type>) -> Result<TExpr> {
        let value = self.transient_value(expr, want)?;
        // Copying the handle, returning it, passing it to a function or
        // push, or storing it in another list must keep the normal allocation.
        if let TKind::Local(id) = value.kind && matches!(value.ty, Type::List(_)) {
            self.scratch.remove(&id);
        }
        Ok(value)
    }

    /// Only for immediate indexing, len, for-each, pop and swap, and for a push or a `var`
    /// argument after `place`. These operations don't retain the list. Child expressions use value().
    fn transient_value(&mut self, expr: &Expr, want: Option<&Type>) -> Result<TExpr> {
        let mut value = self.expr(expr, want)?;
        if value.ty == Type::Nothing {
            return Err(Error::new("no-value", &expr.span, "this function doesn't return a value"));
        }
        if want == Some(&Type::Float) {
            literal_to_float(&mut value);
        }
        Ok(value)
    }

    fn expr(&mut self, expr: &Expr, want: Option<&Type>) -> Result<TExpr> {
        let line = self.line(expr);
        let (ty, kind) = match &expr.kind {
            ExprKind::Int(n) => (Type::Int, TKind::Int(*n)),
            ExprKind::Float(n) => (Type::Float, TKind::Float(*n)),
            ExprKind::Bool(b) => (Type::Bool, TKind::Bool(*b)),
            ExprKind::Text(parts) => return self.text(parts, line),
            ExprKind::Name(name) => {
                // Its value goes here, as if it were typed in this place.
                if let Some(constant) = self.find_const(name) {
                    return Ok(TExpr { line, ..self.constant(constant?)? });
                }
                let (local, _) = self.find(name, &expr.span)?;
                (self.locals[local].clone(), TKind::Local(local))
            }
            ExprKind::Negate(inner) => {
                let value = self.value(inner, want)?;
                match value {
                    TExpr { kind: TKind::Int(n), .. } => (Type::Int, TKind::Int(-n)),
                    TExpr { kind: TKind::Float(n), .. } => (Type::Float, TKind::Float(-n)),
                    TExpr { ty: Type::Int | Type::Float, .. } => (value.ty.clone(), TKind::Negate(Box::new(value))),
                    _ => return Err(Error::new("wrong-operator", &expr.span, format!("`-` doesn't work on {}", value.ty))),
                }
            }
            ExprKind::Not(inner) => (Type::Bool, TKind::Not(Box::new(self.condition(inner)?))),
            ExprKind::Binary(op @ (Op::And | Op::Or), left, right) => {
                let (left, right) = (self.condition(left)?, self.condition(right)?);
                (Type::Bool, TKind::Binary(*op, Box::new(left), Box::new(right)))
            }
            ExprKind::Binary(op, left, right) => {
                let left = self.value(left, None)?;
                let right = self.value(right, None)?;
                return self.binary(*op, left, right, &expr.span);
            }
            ExprKind::Call(name, args) => return self.call(name, args, &expr.span),
            ExprKind::Index(list, index) => {
                let (list, index, item) = self.item(list, index)?;
                (item, TKind::Index(Box::new(list), Box::new(index)))
            }
            ExprKind::Field(base, name) => {
                let base = self.value(base, None)?;
                let (field, ty) = self.field(&base.ty, name, &expr.span)?;
                (ty, TKind::Field(Box::new(base), field))
            }
            ExprKind::Named(name, _) => {
                return Err(Error::new("syntax", &expr.span, format!("`{name}:` only goes before the fields of a struct"))
                    .hint("functions take their values in order, without names"));
            }
            ExprKind::Var(_) => {
                return Err(Error::new("var-argument", &expr.span, "nothing here changes its value, so it takes no `var`")
                    .hint("leave `var` out"));
            }
            ExprKind::List(items) => return self.list(items, want, &expr.span),
            ExprKind::Repeat(value, count) => {
                let want = match want {
                    Some(Type::List(item)) => Some(&**item),
                    _ => None,
                };
                let item = self.value(value, want)?;
                let count = self.value_of(count, &Type::Int)?;
                (Type::List(Box::new(item.ty.clone())), TKind::Repeat(Box::new(item), Box::new(count)))
            }
            ExprKind::If(condition, then, otherwise) => {
                let condition = self.condition(condition)?;
                let (then, otherwise) = match want {
                    // Checked one by one, so that an error points at the wrong side.
                    Some(want) => (self.value_of(then, want)?, self.value_of(otherwise, want)?),
                    None => {
                        let (mut left, mut right) = (self.value(then, None)?, self.value(otherwise, None)?);
                        both_float(&mut left, &mut right);
                        if left.ty != right.ty {
                            let message = format!("the first side gives {}, but this is {}", left.ty, right.ty);
                            let error = Error::new("type-mismatch", &otherwise.span, message);
                            return Err(convert_hint(error, &right.ty, &left.ty));
                        }
                        (left, right)
                    }
                };
                (then.ty.clone(), TKind::If(Box::new(condition), Box::new(then), Box::new(otherwise)))
            }
        };
        Ok(TExpr { ty, kind, line })
    }

    fn item(&mut self, list: &Expr, index: &Expr) -> Result<(TExpr, TExpr, Type)> {
        let checked = self.transient_value(list, None)?;
        let Type::List(item) = checked.ty.clone() else {
            return Err(Error::new("not-a-list", &list.span, format!("`[ ]` only works on lists, but this is {}", checked.ty)));
        };
        Ok((checked, self.value_of(index, &Type::Int)?, *item))
    }

    fn list(&mut self, items: &[Expr], want: Option<&Type>, span: &Span) -> Result<TExpr> {
        let want_item = match want {
            Some(Type::List(item)) => Some(&**item),
            _ => None,
        };
        let mut values = items.iter().map(|i| self.value(i, want_item)).collect::<Result<Vec<_>>>()?;
        // One float among whole-number literals makes it a list of floats.
        if values.iter().any(|v| v.ty == Type::Float) {
            values.iter_mut().for_each(literal_to_float);
        }
        let Some(item) = values.first().map(|v| v.ty.clone()).or(want_item.cloned()) else {
            return Err(Error::new("empty-list", span, "an empty list needs a type").hint("for example `let items: [int] = []`"));
        };
        if let Some(i) = values.iter().position(|v| v.ty != item) {
            let message = format!("this list holds {item}, but this is {}", values[i].ty);
            return Err(convert_hint(Error::new("type-mismatch", &items[i].span, message), &values[i].ty, &item));
        }
        let line = self.lines.line(span.start);
        Ok(TExpr { ty: Type::List(Box::new(item)), kind: TKind::List(values), line })
    }

    fn text(&mut self, parts: &[TextPart], line: u32) -> Result<TExpr> {
        let mut values = Vec::new();
        for part in parts {
            values.push(match part {
                TextPart::Plain(text) => TExpr { ty: Type::Text, kind: TKind::Text(text.clone()), line },
                TextPart::Value(expr) => {
                    let value = self.value(expr, None)?;
                    match value.ty {
                        Type::Text => value,
                        _ => TExpr { ty: Type::Text, kind: TKind::Builtin(Builtin::Str, vec![value]), line },
                    }
                }
            });
        }
        Ok(join(&mut values.into_iter(), parts.len(), line))
    }

    fn binary(&self, op: Op, mut left: TExpr, mut right: TExpr, span: &Span) -> Result<TExpr> {
        let symbol = op.symbol();
        both_float(&mut left, &mut right);
        if left.ty != right.ty {
            let message = format!("`{symbol}` can't mix {} and {}", left.ty, right.ty);
            let error = Error::new("mixed-types", span, message);
            return Err(match (&left.ty, &right.ty) {
                (Type::Int, Type::Float) | (Type::Float, Type::Int) => error.hint("convert the int with `float(...)`"),
                (Type::Text, _) | (_, Type::Text) if op == Op::Add => {
                    error.hint("put values inside text like this: \"total: {x}\"")
                }
                (Type::Text, Type::Int | Type::Float) | (Type::Int | Type::Float, Type::Text) => {
                    error.hint("one side is text; if it is a number, write it without the quotes")
                }
                _ => error,
            });
        }
        let allowed = match op {
            Op::Add => matches!(left.ty, Type::Int | Type::Float | Type::Text),
            Op::Rem => left.ty == Type::Int,
            Op::Equal | Op::NotEqual => !matches!(left.ty, Type::List(_) | Type::Struct(_)),
            _ => matches!(left.ty, Type::Int | Type::Float),
        };
        if !allowed {
            let error = Error::new("wrong-operator", span, format!("`{symbol}` doesn't work on {}", left.ty));
            return Err(match left.ty {
                Type::Struct(_) => error.hint("work with the fields one by one, for example `a.cost == b.cost`"),
                _ => error,
            });
        }
        let ty = if op.level() == 3 { Type::Bool } else { left.ty.clone() };
        let line = self.lines.line(span.start);
        Ok(TExpr { ty, kind: TKind::Binary(op, Box::new(left), Box::new(right)), line })
    }

    fn call(&mut self, name: &str, args: &[Expr], span: &Span) -> Result<TExpr> {
        let line = self.lines.line(span.start);
        if let Some((_, builtin, usage)) = BUILTINS.iter().find(|(builtin, ..)| *builtin == name) {
            return self.builtin(*builtin, name, usage, args, span);
        }
        if let Some(def) = self.structs.get(name).copied() {
            return self.construct(def, args, span);
        }
        let Some((index, function)) = self.signatures.get(name).copied() else {
            let known = self.signatures.keys().copied().chain(BUILTINS.iter().map(|(name, ..)| *name));
            return Err(suggest(Error::new("unknown-function", span, format!("there is no function `{name}`")), name, known));
        };
        self.calls_user = true;
        count_args(name, function.params.len(), args, span).map_err(|error| {
            let params: Vec<_> = function.params.iter().map(|p| format!("{}{}: {}", if p.can_change { "var " } else { "" }, p.name, p.ty)).collect();
            error.hint(format!("it is defined as `fn {name}({})`", params.join(", ")))
        })?;
        let args = args.iter().zip(&function.params).map(|(arg, param)| self.argument(name, arg, param));
        let args = args.collect::<Result<Vec<_>>>()?;
        Ok(TExpr { ty: function.returns.clone(), kind: TKind::Call(index, args), line })
    }

    fn argument(&mut self, function: &str, arg: &Expr, param: &Param) -> Result<TExpr> {
        let ExprKind::Var(place) = &arg.kind else {
            if param.can_change {
                let message = format!("`{function}` changes this value, so the call must say so");
                return Err(Error::new("var-argument", &arg.span, message).hint("write `var` before it"));
            }
            return self.value_of(arg, &param.ty);
        };
        if !param.can_change {
            let message = format!("`{function}` doesn't change `{}`, so it takes no `var`", param.name);
            let hint = format!("leave `var` out, or write `var {}: {}` in the parameters of `{function}`", param.name, param.ty);
            return Err(Error::new("var-argument", &arg.span, message).hint(hint));
        }
        let root = self.place(place)?;
        self.scratch.remove(&root);
        let value = self.transient_value(place, None)?;
        if value.ty != param.ty {
            let message = format!("`var {}` needs exactly {}, but this is {}", param.name, param.ty, value.ty);
            return Err(Error::new("type-mismatch", &place.span, message));
        }
        Ok(TExpr { ty: value.ty.clone(), line: value.line, kind: TKind::Var(Box::new(value)) })
    }

    fn construct(&mut self, def: &StructDef, args: &[Expr], span: &Span) -> Result<TExpr> {
        let example = || {
            let fields: Vec<_> = def.fields.iter().map(|f| format!("{}: ...", f.name)).collect();
            format!("write every field with its name: `{}({})`", def.name, fields.join(", "))
        };
        let mut values = Vec::new();
        let mut given = vec![false; def.fields.len()];
        for arg in args {
            let ExprKind::Named(name, value) = &arg.kind else {
                return Err(Error::new("missing-field", &arg.span, "this value has no field name").hint(example()));
            };
            let Some(field) = def.fields.iter().position(|f| f.name == *name) else {
                let error = Error::new("unknown-field", &arg.span, format!("`{}` has no field `{name}`", def.name));
                return Err(suggest(error, name, def.fields.iter().map(|f| f.name.as_str())));
            };
            if given[field] {
                return Err(Error::new("already-defined", &arg.span, format!("`{name}` is given twice")).hint("keep one of them"));
            }
            given[field] = true;
            values.push((field, self.value_of(value, &def.fields[field].ty)?));
        }
        if let Some(missing) = given.iter().position(|given| !given) {
            let message = format!("`{}` needs a value for `{}`", def.name, def.fields[missing].name);
            return Err(Error::new("missing-field", span, message).hint(example()));
        }
        let line = self.lines.line(span.start);
        Ok(TExpr { ty: Type::Struct(def.name.clone()), kind: TKind::Construct(values), line })
    }

    fn builtin(&mut self, builtin: Builtin, name: &str, usage: &str, args: &[Expr], span: &Span) -> Result<TExpr> {
        let line = self.lines.line(span.start);
        let count = match builtin {
            Builtin::Clock => 0,
            Builtin::Push | Builtin::Min | Builtin::Max => 2,
            Builtin::Swap => 3,
            _ => 1,
        };
        count_args(name, count, args, span).map_err(|e| e.hint(format!("use it like this: `{usage}`")))?;
        let mut values = Vec::new();
        let ty = match builtin {
            Builtin::Clock => Type::Float,
            Builtin::Print | Builtin::Str => {
                values.push(self.value(&args[0], None)?);
                if builtin == Builtin::Print { Type::Nothing } else { Type::Text }
            }
            Builtin::Len => {
                let value = self.transient_value(&args[0], None)?;
                if !matches!(value.ty, Type::Text | Type::List(_)) {
                    let message = format!("`len` needs text or a list, but this is {}", value.ty);
                    return Err(Error::new("type-mismatch", &args[0].span, message));
                }
                values.push(value);
                Type::Int
            }
            Builtin::Push => {
                let list = self.transient_value(&args[0], None)?;
                let Type::List(item) = list.ty.clone() else {
                    let message = format!("`push` needs a list, but this is {}", list.ty);
                    return Err(Error::new("not-a-list", &args[0].span, message));
                };
                let root = self.place(&args[0])?;
                self.scratch.remove(&root);
                values.push(list);
                values.push(self.value_of(&args[1], &item)?);
                Type::Nothing
            }
            Builtin::Pop => {
                let list = self.transient_value(&args[0], None)?;
                let Type::List(item) = list.ty.clone() else {
                    let message = format!("`pop` needs a list, but this is {}", list.ty);
                    return Err(Error::new("not-a-list", &args[0].span, message));
                };
                self.place(&args[0])?;
                values.push(list);
                *item
            }
            Builtin::Swap => {
                let (list, first, _) = self.item(&args[0], &args[1])?;
                values.extend([list, first, self.value_of(&args[2], &Type::Int)?]);
                self.place(&args[0])?;
                Type::Nothing
            }
            Builtin::Min | Builtin::Max | Builtin::Abs => {
                for arg in args {
                    let value = self.value(arg, None)?;
                    if !matches!(value.ty, Type::Int | Type::Float) {
                        let message = format!("`{name}` needs int or float, but this is {}", value.ty);
                        return Err(Error::new("type-mismatch", &arg.span, message));
                    }
                    values.push(value);
                }
                if let [left, right] = &mut values[..] {
                    both_float(left, right);
                    if left.ty != right.ty {
                        let message = format!("`{name}` can't mix {} and {}", left.ty, right.ty);
                        return Err(Error::new("mixed-types", span, message).hint("convert the int with `float(...)`"));
                    }
                }
                values[0].ty.clone()
            }
            Builtin::Int => {
                let value = self.value(&args[0], None)?;
                if value.ty == Type::Int {
                    let error = Error::new("type-mismatch", &args[0].span, "this is already an int");
                    return Err(error.hint("use it without `int(...)`"));
                }
                if value.ty != Type::Float {
                    let message = format!("`int` needs a float, but this is {}", value.ty);
                    return Err(Error::new("type-mismatch", &args[0].span, message));
                }
                values.push(value);
                Type::Int
            }
            Builtin::Float => {
                values.push(self.value_of(&args[0], &Type::Int)?);
                Type::Float
            }
            Builtin::Sqrt => {
                values.push(self.value_of(&args[0], &Type::Float)?);
                Type::Float
            }
        };
        Ok(TExpr { ty, kind: TKind::Builtin(builtin, values), line })
    }
}

impl TExpr {
    /// The variables this value is read from without making a new one. None for a new value.
    pub fn roots(&self, found: &mut Vec<usize>) {
        match &self.kind {
            TKind::Local(local) => found.push(*local),
            TKind::Index(base, _) | TKind::Field(base, _) => base.roots(found),
            TKind::If(_, then, otherwise) => {
                then.roots(found);
                otherwise.roots(found);
            }
            _ => {}
        }
    }
}

/// A value that `pop` or a `var` argument changes can't be read anywhere else in the same
/// statement: the answer would depend on which part runs first.
fn changes_once(kind: &StmtKind) -> Result<()> {
    let parts: Vec<&Expr> = match kind {
        StmtKind::Define { value, .. } => vec![value],
        StmtKind::Assign { target, value, .. } => vec![target, value],
        StmtKind::Expr(value) | StmtKind::Return(Some(value)) => vec![value],
        StmtKind::If { condition, .. } | StmtKind::While { condition, .. } => vec![condition],
        StmtKind::ForRange { from, to, step, .. } => [from, to].into_iter().chain(step).collect(),
        StmtKind::ForEach { list, .. } => vec![list],
        StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => return Ok(()),
    };
    let (mut names, mut changed) = (Vec::new(), Vec::new());
    for part in parts {
        visit(part, &mut |expr| match &expr.kind {
            ExprKind::Name(name) => names.push(name.as_str()),
            ExprKind::Var(place) => changed.push(&**place),
            ExprKind::Call(name, args) if name == "pop" => changed.extend(args),
            _ => {}
        });
    }
    for place in changed {
        let mut root = place;
        while let ExprKind::Index(base, _) | ExprKind::Field(base, _) = &root.kind {
            root = base;
        }
        let ExprKind::Name(name) = &root.kind else { continue };
        // The indexes of the place itself are worked out before it changes.
        let mut own = 0;
        visit(place, &mut |expr| own += usize::from(matches!(&expr.kind, ExprKind::Name(other) if other == name)));
        if names.iter().filter(|other| **other == name).count() > own {
            let message = format!("`{name}` changes here, and the same statement uses it again");
            return Err(Error::new("change-and-use", &place.span, message));
        }
    }
    Ok(())
}

/// Calls `see` with this expression and everything inside it.
fn visit<'e>(expr: &'e Expr, see: &mut impl FnMut(&'e Expr)) {
    see(expr);
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Name(_) => {}
        ExprKind::Text(parts) => {
            for part in parts {
                if let TextPart::Value(value) = part {
                    visit(value, see);
                }
            }
        }
        ExprKind::Negate(a) | ExprKind::Not(a) | ExprKind::Field(a, _) | ExprKind::Named(_, a) | ExprKind::Var(a) => visit(a, see),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) | ExprKind::Repeat(a, b) => {
            visit(a, see);
            visit(b, see);
        }
        ExprKind::Call(_, values) | ExprKind::List(values) => values.iter().for_each(|value| visit(value, see)),
        ExprKind::If(a, b, c) => [a, b, c].into_iter().for_each(|part| visit(part, see)),
    }
}

/// A number, a bool, or text without `{ }`.
fn is_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
        ExprKind::Text(parts) => parts.iter().all(|part| matches!(part, TextPart::Plain(_))),
        ExprKind::Negate(inner) => is_literal(inner),
        _ => false,
    }
}

// Only total, side-effect-free evaluations can be folded. A failed
// operation must still run at the exact point (and line) the user wrote.
fn const_update(expr: &TExpr, id: usize, old: i64) -> Option<i64> {
    match &expr.kind {
        TKind::Int(n) => Some(*n),
        TKind::Local(x) if *x == id => Some(old),
        TKind::Negate(a) => const_update(a, id, old)?.checked_neg(),
        TKind::Binary(op, a, b) => {
            let a = const_update(a, id, old)?;
            let b = const_update(b, id, old)?;
            match op {
                Op::Add => a.checked_add(b),
                Op::Sub => a.checked_sub(b),
                Op::Mul => a.checked_mul(b),
                Op::Div => a.checked_div(b),
                Op::Rem => a.checked_rem(b),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Joins text parts in a balanced tree, so long text needs neither deep recursion nor
/// repeated copying of the same characters.
fn join(parts: &mut impl Iterator<Item = TExpr>, count: usize, line: u32) -> TExpr {
    match count {
        0 => TExpr { ty: Type::Text, kind: TKind::Text(String::new()), line },
        1 => parts.next().expect("`count` is the number of parts"),
        _ => {
            let left = join(parts, count / 2, line);
            let right = join(parts, count - count / 2, line);
            TExpr { ty: Type::Text, kind: TKind::Binary(Op::Add, Box::new(left), Box::new(right)), line }
        }
    }
}

/// Only when the float is exactly the same number, which is always so up to 2 to the power of 53.
fn literal_to_float(value: &mut TExpr) {
    if fits_float(value) {
        match &mut value.kind {
            TKind::Int(n) => value.kind = TKind::Float(*n as f64),
            TKind::If(_, then, otherwise) => {
                literal_to_float(then);
                literal_to_float(otherwise);
            }
            _ => {}
        }
        value.ty = Type::Float;
    }
}

/// An `if` fits only when both sides do: half of it must never change.
fn fits_float(value: &TExpr) -> bool {
    match &value.kind {
        TKind::Int(n) => *n as f64 as i128 == i128::from(*n),
        TKind::Float(_) => true,
        TKind::If(_, then, otherwise) => fits_float(then) && fits_float(otherwise),
        _ => false,
    }
}

/// When one side is a float, a whole-number literal on the other side becomes one too.
fn both_float(left: &mut TExpr, right: &mut TExpr) {
    if left.ty == Type::Float {
        literal_to_float(right);
    } else if right.ty == Type::Float {
        literal_to_float(left);
    }
}

fn always_returns(body: &[TStmt]) -> bool {
    body.iter().any(|stmt| match stmt {
        TStmt::Return(_) => true,
        TStmt::If(_, then, otherwise) => always_returns(then) && always_returns(otherwise),
        // The only other way out of such a loop is a `break`.
        TStmt::While(TExpr { kind: TKind::Bool(true), .. }, body) => !breaks(body),
        _ => false,
    })
}

/// Whether a `break` here leaves the loop around `body`. One in an inner loop only leaves that one.
fn breaks(body: &[TStmt]) -> bool {
    body.iter().any(|stmt| match stmt {
        TStmt::Break => true,
        TStmt::If(_, then, otherwise) => breaks(then) || breaks(otherwise),
        _ => false,
    })
}

fn count_args(name: &str, expected: usize, args: &[Expr], span: &Span) -> Result<()> {
    if args.len() == expected {
        return Ok(());
    }
    let s = if expected == 1 { "" } else { "s" };
    Err(Error::new("wrong-argument-count", span, format!("`{name}` takes {expected} argument{s}, but this gives it {}", args.len())))
}

fn convert_hint(error: Error, from: &Type, to: &Type) -> Error {
    match (from, to) {
        (Type::Int, Type::Float) => error.hint("convert it with `float(...)`"),
        (Type::Float, Type::Int) => error.hint("convert it with `int(...)`, which drops the part after the point"),
        (_, Type::Text) => error.hint("convert it with `str(...)`"),
        _ => error,
    }
}

fn suggest<'n>(error: Error, name: &str, known: impl Iterator<Item = &'n str>) -> Error {
    let limit = if name.chars().count() < 4 { 1 } else { 2 };
    let best = known.map(|k| (distance(name, k, limit), k)).filter(|(d, _)| *d <= limit).min();
    match best {
        Some((_, best)) => error.hint(format!("did you mean `{best}`?")),
        None => error,
    }
}

/// Exact Levenshtein distance up to limit. A path leaving the diagonal
/// band already costs more than any suggestion we can use.
fn distance(a: &str, b: &str, limit: usize) -> usize {
    let too_far = limit + 1;
    if b.is_empty() {
        return a.chars().count();
    }
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let start = i.saturating_sub(limit);
        if start >= b.len() {
            return too_far;
        }
        let end = (i + limit + 1).min(b.len());
        let mut diagonal = row[start];
        row[start] = if start == 0 { i + 1 } else { too_far };
        for j in start..end {
            let replace = diagonal + usize::from(x != b[j]);
            diagonal = row[j + 1];
            row[j + 1] = replace.min(row[j] + 1).min(diagonal + 1);
        }
        if end < b.len() {
            row[end + 1] = too_far;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::distance;

    #[test]
    fn suggestions_keep_insertions_deletions_and_thai() {
        for (a, b, n) in [("กขค", "กค", 1), ("abc", "a", 2), ("a", "abc", 2),
                          ("", "ab", 2), ("xy", "", 2), ("aaaaab", "aaaaba", 2), ("book", "book", 0)] {
            for limit in [1, 2] {
                assert_eq!(distance(a, b, limit).min(limit + 1), n.min(limit + 1));
            }
        }
    }
}

#[test]
fn only_proven_local_buffers_get_a_reuse_slot() {
    let source = r#"
fn leaf() { for i in 0..3 { let inner = [false; i]; print(len(inner)) } }
fn get() -> [int] {
  for i in 0..3 { let row = [0; 1]; return row }
  return [2]
}
fn recurse(i: int) {
  for j in 0..2 {
    let active = [i; j]
    if i > 0 { recurse(i - 1) }
    print(len(active))
  }
}
var out: [[int]] = []
for i in 0..4 {
  var work = [1; i]
  if i > 0 { work[0] = 2 }
  for v in work { print(v) }
  var grows = [0; i]
  push(grows, i)
  let kept = [0; i]
  if i > 2 { push(out, kept) }
  let other = [true; i]
  let alias = other
  var again = [0; i]
  again = [1]
  var lent = [0; i]
  change(var lent)
}
fn change(var list: [int]) { }
"#;
    let program = crate::front_end(source).unwrap();
    let counts: Vec<_> = program.functions.iter().map(|f| f.scratch.len()).collect();
    assert_eq!(counts, [1, 0, 0, 0, 1]);
}
