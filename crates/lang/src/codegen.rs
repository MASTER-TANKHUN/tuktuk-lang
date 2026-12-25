//! Typed tree to native code, through Cranelift.

use crate::ast::{Op, Type};
use crate::checker::{Builtin, TExpr, TFunction, TKind, TProgram, TStmt, TStruct};
use crate::ownership::{is_place, makes_plain_list, owns};
use crate::runtime::{self, Failure};
use cranelift::codegen::ir::{AliasRegion, AliasRegionData, BlockArg, MemFlagsData};
use cranelift::codegen::inline::{Inline, InlineCommand};
use cranelift::codegen::ir::{ExternalName, FuncRef, Function, Inst, InstructionData, Opcode, ValueDef};
use cranelift::prelude::*;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module, default_libcall_names};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// Native code, kept until this is dropped.
pub struct Compiled {
    /// `None` only while dropping.
    module: Option<JITModule>,
    main: extern "C" fn(),
}

impl Compiled {
    pub fn run(&self) {
        (self.main)();
    }
}

impl Drop for Compiled {
    fn drop(&mut self) {
        if let Some(module) = self.module.take() {
            // SAFETY: `main` is the only way into this memory. It can't outlive `self`, and
            // `run` borrows `self` until the program has ended.
            unsafe { module.free_memory() };
        }
    }
}

/// `lowest_stack` is the address below which a call counts as endless recursion.
pub fn compile(program: &TProgram, lowest_stack: usize, profile: bool) -> Compiled {
    let mut flags = settings::builder();
    // The verifier finds mistakes in this file, not in the program, and takes a quarter of the
    // time. The tests and the fuzzers run debug builds, where it is on.
    let verify = if cfg!(debug_assertions) { "true" } else { "false" };
    for (name, value) in [
        ("opt_level", "speed"),
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
        ("is_pic", "false"),
        ("enable_verifier", verify),
        // Nothing ever unwinds through compiled code: an error ends the process.
        ("unwind_info", "false"),
    ] {
        flags.set(name, value).expect("a setting Cranelift knows");
    }
    let isa = cranelift_native::builder().expect("a supported processor").finish(settings::Flags::new(flags));
    let mut jit = JITBuilder::with_isa(isa.expect("valid settings"), default_libcall_names());

    let i = types::I64;
    let runtime: [(&str, *const u8, &[types::Type], Option<types::Type>); 24] = [
        ("fail", runtime::fail as *const u8, &[i, i, i, i], None),
        ("stop", runtime::stop as *const u8, &[i], None),
        ("print", runtime::print as *const u8, &[i, i], None),
        ("to_text", runtime::to_text as *const u8, &[i, i], Some(i)),
        ("join", runtime::join as *const u8, &[i, i], Some(i)),
        ("same_text", runtime::same_text as *const u8, &[i, i], Some(i)),
        ("read_int", runtime::read_int as *const u8, &[i, i, i], Some(i)),
        ("read_float", runtime::read_float as *const u8, &[i, i, i], Some(i)),
        ("text_len", runtime::text_len as *const u8, &[i], Some(i)),
        ("share_text", runtime::share_text as *const u8, &[i], Some(i)),
        ("free_text", runtime::free_text as *const u8, &[i], None),
        ("new_list", runtime::new_list::<i64> as *const u8, &[i, i, i, i], Some(i)),
        ("new_bytes", runtime::new_list::<u8> as *const u8, &[i, i, i, i], Some(i)),
        ("push", runtime::push::<i64> as *const u8, &[i, i, i], Some(i)),
        ("push_byte", runtime::push::<u8> as *const u8, &[i, i, i], Some(i)),
        ("new_rows", runtime::new_rows as *const u8, &[i, i, i, i], Some(i)),
        ("new_copies", runtime::new_copies as *const u8, &[i, i, i, i], Some(i)),
        ("copy_list", runtime::copy_list as *const u8, &[i, i, i], Some(i)),
        ("free_list", runtime::free_list as *const u8, &[i, i], None),
        ("trim_list", runtime::trim_list as *const u8, &[i, i], Some(i)),
        ("free_nested", runtime::free_nested as *const u8, &[i, i], None),
        ("push_row", runtime::push_row as *const u8, &[i, i, i, i], Some(i)),
        ("update_row", runtime::update_row as *const u8, &[i, i, i, i, i, i, types::F64, i], Some(i)),
        ("clock", runtime::clock as *const u8, &[], Some(types::F64)),
    ];
    for (name, address, _, _) in runtime {
        jit.symbol(name, address);
    }
    if profile {
        jit.symbol("profile_switch", crate::profile::switch as *const u8);
    }
    let mut module = JITModule::new(jit);

    let mut runtime_ids = HashMap::new();
    for (name, _, params, returns) in runtime {
        let signature = signature(&module, params.iter().copied(), returns);
        let id = module.declare_function(name, Linkage::Import, &signature).expect("declared once");
        runtime_ids.insert(name, id);
    }
    if profile {
        let sig = signature(&module, [i, i].into_iter(), None);
        let id = module.declare_function("profile_switch", Linkage::Import, &sig).expect("declared once");
        runtime_ids.insert("profile_switch", id);
    }
    let structs: Shapes = program.structs.iter().enumerate().map(|(id, s)| (s.name.as_str(), (id, s))).collect();
    let tags = |s: &TStruct| s.fields.iter().map(|(name, ty)| (name.clone(), tag(ty, &structs))).collect();
    runtime::define_structs(program.structs.iter().map(|s| (s.name.clone(), tags(s))).collect());
    let declare = |(index, function): (usize, &TFunction)| {
        // A struct comes back through memory the caller provides, given as the first parameter.
        let out = matches!(function.returns, Type::Struct(_)).then_some(i);
        let params = function.locals[..function.params].iter().zip(&function.var_params);
        let params = params.flat_map(|(ty, &can_change)| if can_change { vec![i] } else { words(ty, &structs) });
        let returns = (function.returns != Type::Nothing && out.is_none()).then(|| machine_type(&function.returns));
        let mut signature = signature(&module, out.into_iter().chain(params), returns);
        if function.fails {
            // The error, a text, or 0 when there is none. In a register of its own, it costs nearly
            // nothing.
            signature.returns.push(AbiParam::new(i));
        }
        // Windows passes four values in registers. Functions that only call each other can use
        // the way that passes six. Rust calls the main one, so that keeps the usual way.
        if index != program.main {
            signature.call_conv = isa::CallConv::SystemV;
        }
        (format!("user{index}"), signature)
    };
    let signatures: Vec<_> = program.functions.iter().enumerate().map(declare).collect();
    let declare = |(name, signature): &(String, Signature)| {
        module.declare_function(name, Linkage::Local, signature).expect("declared once")
    };
    let function_ids: Vec<FuncId> = signatures.iter().map(declare).collect();

    let in_place: Vec<&[bool]> = program.functions.iter().map(|function| &function.in_place[..]).collect();
    let fails: Vec<bool> = program.functions.iter().map(|function| function.fails).collect();
    let mut context = module.make_context();
    let mut builder_context = FunctionBuilderContext::new();
    // The bodies that go right where they are called, by function.
    let mut small: HashMap<u32, Function> = HashMap::new();
    for index in callees_first(&program.functions) {
        let (function, id) = (&program.functions[index], function_ids[index]);
        context.func.signature = signatures[index].1.clone();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let mut region = |user_id, description| {
            let data = AliasRegionData { user_id, description: std::borrow::Cow::Borrowed(description) };
            builder.func.dfg.alias_regions.insert(data)
        };
        let (headers, items) = (region(1, "list header"), region(2, "list items"));
        let vars = function.locals.iter().map(|ty| words(ty, &structs).into_iter().map(|t| builder.declare_var(t)).collect());
        let mut generator = Generator {
            vars: vars.collect(),
            locals: &function.locals,
            structs: &structs,
            shapes: &program.structs,
            out: None,
            b: builder,
            module: &mut module,
            runtime: &runtime_ids,
            functions: &function_ids,
            profile_caller: profile.then_some(index),
            loops: Vec::new(),
            in_place: &in_place,
            fails: &fails,
            failure: function.fails.then(|| match function.returns {
                Type::Nothing | Type::Struct(_) => Vec::new(),
                _ => words(&function.returns, &structs),
            }),
            given: Vec::new(),
            pending: Vec::new(),
            lenders: Vec::new(),
            borrowed: &function.borrowed,
            moved: &function.moved,
            owned: Vec::new(),
            kept: HashSet::new(),
            rows: Vec::new(),
            failures: Vec::new(),
            fixed: Vec::new(),
            shorter: Vec::new(),
            facts: Facts::default(),
            divided: HashSet::new(),
            calls: Vec::new(),
            headers,
            items,
        };
        let (stack_check, begin) = generator.function(function, lowest_stack, index == program.main);
        let calls = std::mem::take(&mut generator.calls);
        let config = generator.module.target_config();
        generator.b.finalize(config);
        let recursive = calls.iter().any(|call| call.function == index);
        let is_small = context.func.dfg.num_insts() <= SMALL;
        if is_small {
            // Whoever it goes into has checked the stack already, and it takes little of it.
            let skip_check = |f: &mut Function| _ = f.replace(stack_check).jump(begin, &[]);
            // The main program runs once, so there it would only move its loops somewhere else.
            if calls.is_empty() && index != program.main {
                skip_check(&mut context.func);
            }
            let mut body = context.func.clone();
            skip_check(&mut body);
            small.insert(id.as_u32(), body);
        }
        // A small function may be a step of someone else's loop.
        let once = calls.iter().filter(|call| !(is_small || call.in_loop)).map(|call| call.inst).collect();
        let mut inliner = InlineSmall { small: &small, once, left: 1024 };
        // Twice, for a function that calls itself.
        for _ in 0..if recursive { 2 } else { 1 } {
            context.inline(&mut inliner).expect("all calls have checked signatures");
        }
        if recursive {
            // In another function it would only save the first of its calls.
            small.remove(&id.as_u32());
        }
        module.define_function(id, &mut context).expect("the checker only lets valid programs through");
        module.clear_context(&mut context);
    }
    module.finalize_definitions().expect("every function is defined");
    let main = module.get_finalized_function(function_ids[program.main]);
    // SAFETY: `main` was declared above with no parameters and no result, and `Compiled` keeps
    // its memory as long as it can be called.
    let main = unsafe { std::mem::transmute::<*const u8, extern "C" fn()>(main) };
    Compiled { module: Some(module), main }
}

/// Every function after those it calls, except in a circle.
fn callees_first(functions: &[TFunction]) -> Vec<usize> {
    fn add(index: usize, functions: &[TFunction], seen: &mut [bool], order: &mut Vec<usize>) {
        if !std::mem::replace(&mut seen[index], true) {
            each_expr(&functions[index].body, &mut |expr| {
                if let TKind::Call(callee, _) = expr.kind {
                    add(callee, functions, seen, order);
                }
            });
            order.push(index);
        }
    }
    let mut order = Vec::new();
    let mut seen = vec![false; functions.len()];
    (0..functions.len()).for_each(|index| add(index, functions, &mut seen, &mut order));
    order
}

fn user_function(f: &Function, name: &ExternalName) -> Option<u32> {
    let ExternalName::User(key) = name else { return None };
    let target = &f.params.user_named_funcs()[*key];
    (target.namespace == 0).then_some(target.index)
}

/// How many instructions a function can have to be written where it is called.
const SMALL: usize = 160;

struct InlineSmall<'a> {
    small: &'a HashMap<u32, Function>,
    /// The calls that run once, where it would only take longer to compile.
    once: HashSet<Inst>,
    /// How many instructions may still come in.
    left: usize,
}

impl Inline for InlineSmall<'_> {
    fn inline(&mut self, caller: &Function, call: Inst, _: Opcode, callee: FuncRef, _: &[Value]) -> InlineCommand<'_> {
        let body = user_function(caller, &caller.dfg.ext_funcs[callee].name).and_then(|id| self.small.get(&id));
        let Some(body) = body.filter(|body| body.dfg.num_insts() <= self.left && !self.once.contains(&call)) else {
            return InlineCommand::KeepCall;
        };
        self.left -= body.dfg.num_insts();
        InlineCommand::Inline { callee: std::borrow::Cow::Borrowed(body), visit_callee: false }
    }
}

fn signature(
    module: &JITModule,
    params: impl Iterator<Item = types::Type>,
    returns: Option<types::Type>,
) -> Signature {
    let mut signature = module.make_signature();
    signature.params.extend(params.map(AbiParam::new));
    signature.returns.extend(returns.map(AbiParam::new));
    signature
}

fn machine_type(ty: &Type) -> types::Type {
    match ty {
        Type::Float => types::F64,
        Type::Bool => types::I8,
        _ => types::I64,
    }
}

/// Each struct by name, with its number and fields.
type Shapes<'a> = HashMap<&'a str, (usize, &'a TStruct)>;

/// The machine values that hold one value of this type: one for each field of a struct.
fn words(ty: &Type, structs: &Shapes) -> Vec<types::Type> {
    match ty {
        Type::Struct(name) => structs[name.as_str()].1.fields.iter().map(|(_, ty)| machine_type(ty)).collect(),
        _ => vec![machine_type(ty)],
    }
}

fn tag(ty: &Type, structs: &Shapes) -> i64 {
    match ty {
        Type::Int | Type::Nothing => 0,
        Type::Float => 1,
        Type::Bool => 2,
        Type::Text => runtime::TEXT,
        Type::Struct(name) => runtime::STRUCT + structs[name.as_str()].0 as i64,
        Type::List(item) => runtime::LIST + tag(item, structs),
    }
}

/// Lists that a block frees when it ends.
#[derive(Clone)]
struct Owned {
    vars: Vec<Variable>,
    ty: Type,
    /// Some of them may have moved away, and then hold 0.
    may_be_gone: bool,
}

/// A call from one function of the program to another.
struct UserCall {
    inst: Inst,
    function: usize,
    in_loop: bool,
}

struct Generator<'a> {
    b: FunctionBuilder<'a>,
    module: &'a mut JITModule,
    runtime: &'a HashMap<&'static str, FuncId>,
    functions: &'a [FuncId],
    profile_caller: Option<usize>,
    /// One for each word of each local.
    vars: Vec<Vec<Variable>>,
    locals: &'a [Type],
    structs: &'a Shapes<'a>,
    shapes: &'a [TStruct],
    /// Where a function that returns a struct writes it.
    out: Option<Value>,
    /// For each function and parameter, whether it is a list that can be passed as it is although
    /// it has `var`.
    in_place: &'a [&'a [bool]],
    /// For each function, whether it gives an error too.
    fails: &'a [bool],
    /// When this one does, the types of the machine values it returns next to it.
    failure: Option<Vec<types::Type>>,
    /// What `TKind::Given` is.
    given: Vec<Value>,
    /// What this statement has made so far and still needs. No variable owns it yet, so a `try` that
    /// ends the function has to free it.
    pending: Vec<(Vec<Value>, Type)>,
    /// The other `var` parameters, each with where the caller keeps the value. They live in
    /// registers here, and go back when the function ends.
    lenders: Vec<(usize, Value)>,
    borrowed: &'a HashSet<usize>,
    moved: &'a HashSet<usize>,
    /// The variables that own lists, for each open block. They are freed when it ends.
    owned: Vec<Vec<Owned>>,
    /// Variables in a loop whose next list goes where the one from the round before was.
    kept: HashSet<usize>,
    /// Lists in a list that stay where they are through the loops around this point, each with its
    /// address, or 0 when there is no such row.
    rows: Vec<(Row, Value)>,
    /// Where each kind of error on each line goes, written at the end of the function.
    failures: Vec<(Failure, u32, Block)>,
    /// The variables that the loop about to start only reads, with their values.
    fixed: Vec<(Variable, Value)>,
    /// The variables with a list that this loop may make shorter.
    shorter: Vec<Variable>,
    facts: Facts,
    /// Each pair of variables where the function divides the first by the second.
    divided: HashSet<(usize, usize)>,
    calls: Vec<UserCall>,
    /// Where `continue` and `break` go, and how many blocks were open around the loop, innermost
    /// last.
    loops: Vec<(Block, Block, usize)>,
    /// Writing an item never changes a list's header, so the optimizer may keep headers in
    /// registers while a loop fills a list.
    headers: AliasRegion,
    items: AliasRegion,
}

/// A machine value, or the number it always is.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Term {
    Value(Value),
    Int(i64),
}

/// What has been calculated or checked on every way to this point. Cranelift leaves checked
/// arithmetic and repeated checks as they are, so nothing is written twice in the first place.
/// Debug builds check again wherever they rely on a fact.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Fact {
    /// `l op r` fits in an int. With its result.
    Fits(Op, Term, Term),
    /// An int that isn't 0.
    NotZero(Term),
    /// `l / r` fits in an int.
    Divides(Term, Term),
    /// The function has `l / r` somewhere, and not only `l % r`.
    DividesToo(Term, Term),
    /// `l / r`, which didn't fail. With its result.
    Quotient(Term, Term),
    /// The same, but divided by 1 if `r` is -1, so that it can't fail.
    Halfway(Term, Term),
    /// `l * r` for a loop where both stay the same, or the lowest int when it is too big.
    Ready(Term, Term),
    /// An int from 0 on.
    Natural(Term),
    /// The first is from 0 on and below the second.
    Below(Term, Term),
    /// A list, as it was after being shortened this many times. With its length.
    Length(Term, u32),
}

#[derive(Default)]
struct Facts {
    known: HashMap<Fact, Value>,
    /// In the order they were learned. The last ones are forgotten where a block ends.
    order: Vec<Fact>,
    /// How many times each list may have become shorter. Every list has one owner, so nothing but
    /// a `pop` or `var` on the variable itself can do that.
    shortened: HashMap<Term, u32>,
}

/// `list[index]` that gives a list, with a variable or a number for the index.
#[derive(Clone, Copy, PartialEq)]
struct Row {
    list: usize,
    index: Option<usize>,
    /// Only when there is no variable, otherwise 0.
    number: i64,
}

impl Row {
    fn of(expr: &TExpr) -> Option<Row> {
        let (TKind::Index(list, index), Type::List(_)) = (&expr.kind, &expr.ty) else { return None };
        let TKind::Local(list) = list.kind else { return None };
        match index.kind {
            TKind::Local(index) => Some(Row { list, index: Some(index), number: 0 }),
            TKind::Int(number) => Some(Row { list, index: None, number }),
            _ => None,
        }
    }
}

fn each_expr<'e>(body: &'e [TStmt], see: &mut dyn FnMut(&'e TExpr)) {
    for stmt in body {
        let (parts, bodies) = stmt.parts();
        parts.into_iter().for_each(|part| part.visit(&mut |expr| see(expr)));
        bodies.into_iter().for_each(|body| each_expr(body, see));
    }
}

/// What a loop does.
#[derive(Default)]
struct Survey<'e> {
    /// The rows it reads.
    rows: Vec<Row>,
    /// Each `l * r` in an index such as `l * r + i`.
    products: Vec<&'e TExpr>,
    read: HashSet<usize>,
    /// Every variable that gets another value, or whose inner lists may get another place.
    changed: HashSet<usize>,
    /// Those with a list that may lose items.
    shorter: HashSet<usize>,
    /// The variables that begin in it.
    inner: HashSet<usize>,
}

impl<'e> Survey<'e> {
    fn look_at_index(&mut self, index: &'e TExpr) {
        if let TKind::Binary(Op::Add, a, b) = &index.kind {
            let is_product = |side: &&TExpr| matches!(&side.kind, TKind::Binary(Op::Mul, l, r) if is_leaf(l) && is_leaf(r));
            self.products.extend([&**a, &**b].into_iter().filter(is_product));
        }
    }

    fn look(&mut self, stmt: &'e TStmt, structs: &[TStruct]) {
        let (mut places, mut shorter): (Vec<&TExpr>, Vec<&TExpr>) = (Vec::new(), Vec::new());
        match stmt {
            TStmt::Let(local, _) | TStmt::ForRange { local, .. } | TStmt::ForEach { local, .. } => {
                self.changed.insert(*local);
                self.inner.insert(*local);
            }
            TStmt::Set(local, _) | TStmt::SetField { local, .. } => _ = self.changed.insert(*local),
            TStmt::SetItem { list, value, .. } if owns(&value.ty, structs) => places.push(list),
            _ => {}
        }
        if let TStmt::SetItem { index, .. } = stmt {
            self.look_at_index(index);
        }
        let (parts, bodies) = stmt.parts();
        for part in parts {
            part.visit(&mut |expr| match &expr.kind {
                TKind::Var(place) => shorter.push(place),
                TKind::Builtin(Builtin::Pop, args) => shorter.push(&args[0]),
                TKind::Move(place) => places.push(place),
                TKind::Builtin(Builtin::Push | Builtin::Swap, args) => places.push(&args[0]),
                TKind::Local(local) => _ = self.read.insert(*local),
                TKind::Index(_, index) => {
                    self.look_at_index(index);
                    self.rows.extend(Row::of(expr).filter(|row| !self.rows.contains(row)));
                }
                _ => {}
            });
        }
        for (places, gets_shorter) in [(places, false), (shorter, true)] {
            let mut roots = Vec::new();
            places.into_iter().for_each(|place| place.roots(&mut roots));
            self.changed.extend(&roots);
            if gets_shorter {
                self.shorter.extend(roots);
            }
        }
        bodies.into_iter().flatten().for_each(|stmt| self.look(stmt, structs));
    }
}

impl Generator<'_> {
    /// Gives the jump that checks the stack, and where it goes when there is enough.
    fn function(&mut self, function: &TFunction, lowest_stack: usize, is_main: bool) -> (Inst, Block) {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.enter(entry);

        let stack = self.b.ins().get_stack_pointer(types::I64);
        let too_deep = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, stack, lowest_stack as i64);
        self.fail_if(too_deep, Failure::Recursion, function.line, None);
        let stack_check = self.b.func.layout.last_inst(entry).expect("it was just written");
        let begin = self.b.current_block().expect("there is always one");

        let mut params = self.b.block_params(entry).to_vec().into_iter();
        if matches!(function.returns, Type::Struct(_)) {
            self.out = params.next();
        }
        for (local, ty) in function.locals[..function.params].iter().enumerate() {
            let values = if function.var_params[local] && !function.in_place[local] {
                let lender = params.next().expect("the signature has every parameter");
                self.lenders.push((local, lender));
                let tys = self.word_types(ty);
                self.load_fields(lender, &tys)
            } else {
                params.by_ref().take(self.vars[local].len()).collect()
            };
            self.set_words(local, &values);
        }
        each_expr(&function.body, &mut |expr| {
            if let TKind::Binary(Op::Div, l, r) = &expr.kind && let (TKind::Local(l), TKind::Local(r)) = (&l.kind, &r.kind) {
                self.divided.insert((*l, *r));
            }
        });
        self.owned.push(Vec::new());
        self.statements(&function.body);
        if function.returns == Type::Nothing {
            // The end of the program frees everything at once, unless it is being watched.
            if !is_main || cfg!(debug_assertions) {
                self.free_owned(0);
            }
            self.leave(&[]);
        } else {
            // The checker proved that every path has returned by now.
            self.b.ins().trap(TrapCode::unwrap_user(1));
        }
        self.report_failures();
        (stack_check, begin)
    }

    /// Goes on in this block. Every way into it must exist by now: then Cranelift knows at once
    /// which variables are still what they were, and doesn't read them again.
    fn enter(&mut self, block: Block) {
        self.b.seal_block(block);
        self.b.switch_to_block(block);
    }

    /// Nothing gets past a `return` or `break`, so there is no way from there into `to`.
    fn jump(&mut self, to: Block, args: &[BlockArg]) {
        if self.b.is_unreachable() {
            self.b.ins().trap(TrapCode::unwrap_user(1));
        } else {
            self.b.ins().jump(to, args);
        }
    }

    // ---- facts

    fn term(&self, value: Value) -> Term {
        let dfg = &self.b.func.dfg;
        let value = dfg.resolve_aliases(value);
        match dfg.value_def(value) {
            ValueDef::Result(inst, _) if let InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } = dfg.insts[inst] => Term::Int(imm.bits()),
            _ => Term::Value(value),
        }
    }

    fn learn(&mut self, fact: Fact, value: Value) {
        if let Entry::Vacant(place) = self.facts.known.entry(fact) {
            place.insert(value);
            self.facts.order.push(fact);
        }
    }

    fn known(&self, fact: Fact) -> Option<Value> {
        self.facts.known.get(&fact).copied()
    }

    fn known_facts(&self) -> usize {
        self.facts.order.len()
    }

    /// Goes back to the first `count` facts, where the way that led to the others ends.
    fn forget(&mut self, count: usize) {
        for fact in self.facts.order.drain(count..) {
            self.facts.known.remove(&fact);
        }
    }

    fn is_natural(&self, term: Term) -> bool {
        matches!(term, Term::Int(0..)) || self.known(Fact::Natural(term)).is_some()
    }

    /// In a debug build, stops at once when a fact turns out to be wrong.
    fn doubt(&mut self, wrong: impl FnOnce(&mut Self) -> Value) {
        if cfg!(debug_assertions) {
            let wrong = wrong(self);
            self.b.ins().trapnz(wrong, TrapCode::unwrap_user(2));
        }
    }

    // ---- statements

    /// Whoever asks for this has to `forget` what was learned in it.
    fn block(&mut self, body: &[TStmt]) {
        self.owned.push(Vec::new());
        if self.statements(body) {
            self.free_owned(self.owned.len() - 1);
        }
        self.owned.pop();
    }

    /// Whether the end can be reached.
    fn statements(&mut self, body: &[TStmt]) -> bool {
        for stmt in body {
            let known = self.rows.len();
            self.load_rows(stmt);
            self.statement(stmt);
            self.rows.truncate(known);
            // Nothing after these can run.
            if matches!(stmt, TStmt::Return(_) | TStmt::Break | TStmt::Continue) {
                return false;
            }
        }
        true
    }

    /// Code can't be added after a jump, so whatever follows goes to a block nothing reaches.
    fn unreachable_from_here(&mut self) {
        let block = self.b.create_block();
        self.enter(block);
    }

    // Conditions consume control flow. Keep the value-producing path for stored bools.
    /// Gives how many facts hold on both ways. The ones after that only hold in `yes`.
    fn br_cond(&mut self, cond: &TExpr, yes: Block, no: Block) -> usize {
        match &cond.kind {
            TKind::Binary(op @ (Op::And | Op::Or), left, right) => {
                let more = self.b.create_block();
                let both = if *op == Op::And { self.br_cond(left, more, no) } else { self.br_cond(left, yes, more) };
                if *op == Op::Or {
                    self.forget(both);
                }
                self.enter(more);
                self.br_cond(right, yes, no);
                if *op == Op::Or {
                    self.forget(both);
                }
                both
            }
            TKind::Not(inner) => {
                let both = self.br_cond(inner, no, yes);
                self.forget(both);
                both
            }
            _ => {
                let value = self.expr(cond);
                self.b.ins().brif(value, yes, &[], no, &[]);
                self.known_facts()
            }
        }
    }

    // Only speculate integer operations with a range proof or one exact failure
    // site. Everything else (especially calls, indexing and multi-line arithmetic)
    // stays on the normal, lazy path with its original source locations.
    fn select(&mut self, cond: &TExpr, a: &TExpr, b: &TExpr) -> Option<Value> {
        let is = |e: &TExpr, local: usize| matches!(e.kind, TKind::Local(x) if x == local);
        if a.ty != Type::Int {
            return None;
        }
        // `x` may be a calculation such as `u + v` (see `same`). The condition computes it first,
        // and the chosen side would compute the same value again, so once is enough.
        if let TKind::Binary(cmp, lhs, limit) = &cond.kind
            && same(lhs, b)
            && let TKind::Int(k) = limit.kind
            && let TKind::Binary(op, x, amount) = &a.kind
            && same(x, b)
            && let TKind::Int(d) = amount.kind
        {
            // x >= k and k >= 0 imply 0 <= x-k <= MAX.
            // x < 0 and d >= 0 imply MIN <= x+d < MAX.
            let delta = match (cmp, op) {
                (Op::GreaterEqual, Op::Sub) if k == d && k >= 0 => -d,
                (Op::Less, Op::Add) if k == 0 && d >= 0 => d,
                _ => return None,
            };
            let old = self.expr(b);
            let limit = self.int(k);
            let flag = self.compare(*cmp, &Type::Int, old, limit);
            let new = self.b.ins().iadd_imm_s(old, delta);
            return Some(self.b.ins().select(flag, new, old));
        }
        if is_leaf(a) && is_leaf(b) {
            let flag = self.expr(cond);
            let (left, right) = (self.expr(a), self.expr(b));
            return Some(self.b.ins().select(flag, left, right));
        }
        // A parity test can select a signed half (even inputs only) or c*x+d.
        // The check on x is independent of the multiply. Only the selected arm
        // can fail. If MAX % c >= d >= 0, adding d after a valid product fits.
        if let TKind::Binary(Op::Equal, rem, zero) = &cond.kind
            && matches!(zero.kind, TKind::Int(0))
            && let TKind::Binary(Op::Rem, n, two) = &rem.kind
            && let TKind::Local(old) = n.kind
            && matches!(two.kind, TKind::Int(2))
            && let TKind::Binary(Op::Div, x, div) = &a.kind
            && is(x, old) && matches!(div.kind, TKind::Int(2))
            && let TKind::Binary(Op::Add, product, add) = &b.kind
            && let TKind::Int(d) = add.kind
            && let TKind::Binary(Op::Mul, factor, y) = &product.kind
            && is(y, old)
            && let TKind::Int(c) = factor.kind
            && c > 1 && (0..=i64::MAX % c).contains(&d)
        {
            let x = self.expr(n);
            let bit = self.b.ins().band_imm_u(x, 1);
            let odd = self.b.ins().ireduce(types::I8, bit);
            let lower = i64::MIN / c;
            let width = i64::MAX / c - lower;
            let shifted = self.b.ins().iadd_imm_s(x, -lower);
            let outside = self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, shifted, width);
            let fail = self.b.ins().band(odd, outside);
            self.fail_if(fail, Failure::TooBig, product.line, None);
            let half = self.b.ins().sshr_imm_u(x, 1);
            let mul = if matches!(c, 3 | 5 | 9) {
                let shifted = self.b.ins().ishl_imm_u(x, i64::from((c - 1).trailing_zeros()));
                self.b.ins().iadd(shifted, x)
            } else {
                self.b.ins().imul_imm_s(x, c)
            };
            let sum = self.b.ins().iadd_imm_s(mul, d);
            return Some(self.b.ins().select(odd, sum, half));
        }
        None
    }

    // Recognize only one flat update. No calls, writes to locals, or hidden
    // effects can occur in the addresses. A failed proof takes the original
    // checked loop, including its partial writes and first error location.
    fn row_loop(&mut self, j: usize, from: Value, to: Value, body: &[TStmt]) -> Option<Block> {
        let [TStmt::SetItem { list, index, field: None, op: Some(op @ (Op::Add | Op::Sub)), value, .. }] = body else {
            return None;
        };
        let dst = self.fixed_list(list)?;
        let TKind::Binary(Op::Mul, factor, source) = &value.kind else { return None };
        if value.ty != Type::Float || !matches!(factor.kind, TKind::Float(_) | TKind::Local(_)) {
            return None;
        }
        let TKind::Index(array, subscript) = &source.kind else { return None };
        let src = self.fixed_list(array)?;
        let a = row_base(index, j)?;
        let b = row_base(subscript, j)?;
        let slow = self.b.create_block();
        let done = self.b.create_block();
        let a = self.row_offset(a, slow);
        let b = self.row_offset(b, slow);
        for (list, address) in [(list, dst), (array, src)] {
            // A row that isn't there leaves it to the slow loop, which reports the line.
            if matches!(list.kind, TKind::Index(..)) {
                let next = self.b.create_block();
                self.b.ins().brif(address, next, &[], slow, &[]);
                self.enter(next);
            }
        }
        let factor = self.expr(factor);
        let sub = self.int(i64::from(*op == Op::Sub));
        let ok = self.call_runtime("update_row", &[dst, src, a, b, from, to, factor, sub]).expect("returns a flag");
        self.b.ins().brif(ok, done, &[], slow, &[]);
        self.enter(slow);
        Some(done)
    }

    /// Reads where the rows are that stay the same through a loop, once before it. A row that isn't
    /// there is no mistake yet: the loop may never get to it.
    fn load_rows(&mut self, stmt: &TStmt) {
        if !matches!(stmt, TStmt::While(..) | TStmt::ForRange { .. } | TStmt::ForEach { .. }) {
            return;
        }
        let mut survey = Survey::default();
        survey.look(stmt, self.shapes);
        let Survey { rows, products, read, changed, shorter, inner } = survey;
        // Sorted, so that the same program always gives the same code.
        let words = |locals: std::collections::hash_set::Difference<usize, _>| -> Vec<Variable> {
            let mut locals: Vec<usize> = locals.copied().collect();
            locals.sort_unstable();
            locals.into_iter().flat_map(|local| self.vars[local].clone()).collect()
        };
        let fixed = words(read.difference(&changed));
        self.shorter = words(shorter.difference(&inner));
        self.fixed = fixed.into_iter().map(|var| (var, self.b.use_var(var))).collect();
        for product in products {
            let TKind::Binary(_, l, r) = &product.kind else { continue };
            if [l, r].into_iter().any(|side| matches!(side.kind, TKind::Local(local) if changed.contains(&local))) {
                continue;
            }
            let [l, r] = [l, r].map(|side| self.expr(side));
            let (lt, rt) = (self.term(l), self.term(r));
            let known = [Fact::Fits(Op::Mul, lt, rt), Fact::Ready(lt, rt)].into_iter().any(|fact| self.known(fact).is_some());
            if !known {
                let (result, overflow) = self.checked(Op::Mul, l, r);
                let lowest = self.int(i64::MIN);
                let ready = self.b.ins().select(overflow, lowest, result);
                self.learn(Fact::Ready(lt, rt), ready);
            }
        }
        for row in rows {
            let fixed = !changed.contains(&row.list) && row.index.is_none_or(|index| !changed.contains(&index));
            if !fixed || self.rows.iter().any(|(known, _)| *known == row) {
                continue;
            }
            let list = self.b.use_var(self.var(row.list));
            let index = match row.index {
                Some(index) => self.b.use_var(self.var(index)),
                None => self.int(row.number),
            };
            let [inside, done] = [(); 2].map(|()| self.b.create_block());
            let address = self.b.append_block_param(done, types::I64);
            let len = self.length(list);
            let is_inside = self.b.ins().icmp(IntCC::UnsignedLessThan, index, len);
            let none = self.int(0);
            self.b.ins().brif(is_inside, inside, &[], done, &[BlockArg::Value(none)]);
            self.enter(inside);
            let place = self.unchecked_address(list, index, &Type::List(Box::new(Type::Int)));
            let found = self.load_item(place, &Type::Int);
            self.jump(done, &[BlockArg::Value(found)]);
            self.enter(done);
            self.rows.push((row, address));
        }
    }

    /// The address of a list that stays where it is through the loop: a variable, or `m[row]` of one.
    fn fixed_list(&mut self, list: &TExpr) -> Option<Value> {
        match list.kind {
            TKind::Local(local) => Some(self.b.use_var(self.var(local))),
            _ => self.known_row(list),
        }
    }

    fn known_row(&self, expr: &TExpr) -> Option<Value> {
        let row = Row::of(expr)?;
        self.rows.iter().find(|(known, _)| *known == row).map(|&(_, address)| address)
    }

    fn row_offset(&mut self, base: Option<&TExpr>, slow: Block) -> Value {
        let Some(base) = base else { return self.int(0) };
        if let TKind::Binary(Op::Mul, l, r) = &base.kind {
            let (l, r) = (self.expr(l), self.expr(r));
            let (offset, overflow) = self.b.ins().smul_overflow(l, r);
            let next = self.b.create_block();
            self.b.ins().brif(overflow, slow, &[], next, &[]);
            self.enter(next);
            offset
        } else {
            self.expr(base)
        }
    }

    fn statement(&mut self, stmt: &TStmt) {
        match stmt {
            TStmt::Let(local, value) | TStmt::Set(local, value) if self.fields(&value.ty).is_some() => {
                let values = self.values(value);
                self.store_local(*local, &values, &value.ty, matches!(stmt, TStmt::Set(..)));
            }
            TStmt::Let(local, value) if self.kept.contains(local) => {
                let var = self.var(*local);
                let new = self.plain_list(value, Some(var), false);
                self.b.def_var(var, new);
            }
            TStmt::Set(local, value) if makes_plain_list(value) => {
                let var = self.var(*local);
                let new = self.plain_list(value, Some(var), true);
                self.b.def_var(var, new);
            }
            TStmt::Let(local, value) | TStmt::Set(local, value) => {
                let value = self.expr(value);
                self.store_local(*local, &[value], &self.locals[*local], matches!(stmt, TStmt::Set(..)));
            }
            TStmt::SetField { local, field, value } => {
                let var = self.vars[*local][*field];
                let new = self.expr(value);
                let old = self.b.use_var(var);
                self.free(&[old], &value.ty, self.moved.contains(local));
                self.b.def_var(var, new);
            }
            TStmt::SetItem { list, index, field, op, value, line } => {
                let item = self.item_type(list);
                let list = self.expr(list);
                let index = match self.loose_sum(index) {
                    Some((at, sum)) if self.known(sum).is_none() => {
                        // Before the value, where a sum that is too big would be found. One that is
                        // simply below 0 is only a mistake after it.
                        let wrong = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, at, 0);
                        self.check_loose(wrong, index, at, sum, None);
                        at
                    }
                    Some((at, _)) => at,
                    None => self.expr(index),
                };
                let ty = &value.ty;
                let values = self.values(value);
                // The value comes first, so its errors do too.
                let address = self.item_address(list, index, &item, *line);
                let offset = field.map_or(0, |field| 8 * field as i32);
                // Joining takes the old text over.
                let before = if op.is_none() && owns(ty, self.shapes) {
                    let tys = self.word_types(ty);
                    tys.iter().enumerate().map(|(i, ty)| self.load_at(address, offset + 8 * i as i32, ty)).collect()
                } else {
                    Vec::new()
                };
                let given = values;
                let values = match op {
                    None => given.clone(),
                    Some(op) => {
                        let current = self.load_at(address, offset, ty);
                        vec![self.binary(*op, ty, current, given[0], *line, None)]
                    }
                };
                match (self.fields(&item), field) {
                    (Some(fields), None) => self.store_fields(address, 0, &values, &fields),
                    (Some(fields), Some(field)) => self.store_fields(address, offset, &values, &fields[*field..=*field]),
                    _ => {
                        let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                        self.b.ins().store(flags, values[0], address, 0);
                    }
                }
                self.free(&before, ty, false);
                if op.is_some() {
                    self.free_temporary(value, &given);
                }
            }
            TStmt::Expr(expr) if owns(&expr.ty, self.shapes) => {
                let values = self.values(expr);
                self.free(&values, &expr.ty, false);
            }
            TStmt::Expr(expr) => {
                self.call_or_value(expr);
            }
            TStmt::If(condition, then, otherwise) => {
                // Counting: it adds 0 when the condition is false, so the check stays exact. On data
                // without a pattern, a branch would be guessed wrong again and again.
                if let ([TStmt::Set(local, sum)], []) = (&then[..], &otherwise[..])
                    && let TKind::Binary(op @ (Op::Add | Op::Sub), old, amount) = &sum.kind
                    && matches!(old.kind, TKind::Local(old) if old == *local)
                    && let TKind::Int(amount) = amount.kind
                    && !matches!(condition.kind, TKind::Binary(Op::Or, ..))
                {
                    // After an `and`, only the last part decides without a branch. The ones before
                    // it often say whether that part can run at all.
                    let (first, last) = match &condition.kind {
                        TKind::Binary(Op::And, first, last) => (Some(&**first), &**last),
                        _ => (None, condition),
                    };
                    let after = first.map(|first| {
                        let [more, after] = [(); 2].map(|()| self.b.create_block());
                        let both = self.br_cond(first, more, after);
                        self.enter(more);
                        (after, both)
                    });
                    let flag = self.expr(last);
                    let (amount, zero) = (self.int(amount), self.int(0));
                    let amount = self.b.ins().select(flag, amount, zero);
                    let old = self.b.use_var(self.var(*local));
                    let new = self.binary(*op, &Type::Int, old, amount, sum.line, None);
                    self.b.def_var(self.var(*local), new);
                    if let Some((after, both)) = after {
                        self.jump(after, &[]);
                        self.enter(after);
                        self.forget(both);
                    }
                    return;
                }
                if let [TStmt::Set(local, a)] = &then[..] {
                    let old = TExpr { ty: a.ty.clone(), kind: TKind::Local(*local), line: a.line };
                    let b = match &otherwise[..] {
                        [TStmt::Set(other, b)] if other == local => Some(b),
                        // Keeping the old value is left to a branch when the new one is free.
                        [] if matches!(a.kind, TKind::Binary(..)) => Some(&old),
                        _ => None,
                    };
                    if let Some(value) = b.and_then(|b| self.select(condition, a, b)) {
                        self.b.def_var(self.var(*local), value);
                        return;
                    }
                }
                let [then_block, else_block, after] = [(); 3].map(|()| self.b.create_block());
                let both = self.br_cond(condition, then_block, else_block);
                for (block, body) in [(then_block, then), (else_block, otherwise)] {
                    self.enter(block);
                    self.block(body);
                    self.jump(after, &[]);
                    self.forget(both);
                }
                self.enter(after);
            }
            TStmt::While(condition, body) => {
                self.loop_with(|g, yes, no| g.br_cond(condition, yes, no), |_| {}, |_, _| {}, body);
            }
            TStmt::ForRange { local, from, to, step: None, reverse: false, body } => {
                let from = self.expr(from);
                let to = self.expr(to);
                let known = self.known_facts();
                let done = self.row_loop(*local, from, to, body);
                let var = self.var(*local);
                self.b.def_var(var, from);
                self.loop_with(
                    |g, yes, no| {
                        let i = g.b.use_var(var);
                        let cond = g.b.ins().icmp(IntCC::SignedLessThan, i, to);
                        g.b.ins().brif(cond, yes, &[], no, &[]);
                        g.known_facts()
                    },
                    |g| g.learn_range(var, from, to),
                    // This can't overflow: the variable was below `to` a moment ago.
                    |g, _| g.add_one(var),
                    body,
                );
                if let Some(done) = done {
                    self.jump(done, &[]);
                    self.enter(done);
                    self.forget(known);
                }
            }
            TStmt::ForRange { local, from, to, step, reverse, body } => {
                let from = self.expr(from);
                let to = self.expr(to);
                let by = match step {
                    Some(step) => {
                        let by = self.expr(step);
                        let bad = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, by, 1);
                        self.fail_if(bad, Failure::Step, step.line, Some((by, by)));
                        by
                    }
                    None => self.int(1),
                };
                let var = self.var(*local);
                let known = self.known_facts();
                let done = self.b.create_block();
                if *reverse {
                    let some = self.b.create_block();
                    let any = self.b.ins().icmp(IntCC::SignedLessThan, from, to);
                    self.b.ins().brif(any, some, &[], done, &[]);
                    self.enter(some);
                    // Start at the highest number a step lands on. Read as unsigned, the
                    // distance fits even from the lowest int to the highest.
                    let top = self.b.ins().iadd_imm_s(to, -1);
                    let distance = self.b.ins().isub(top, from);
                    let extra = self.b.ins().urem(distance, by);
                    let first = self.b.ins().isub(top, extra);
                    self.b.def_var(var, first);
                } else {
                    self.b.def_var(var, from);
                }
                self.loop_with(
                    |g, yes, no| {
                        let i = g.b.use_var(var);
                        let cond = if *reverse {
                            g.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, i, from)
                        } else {
                            g.b.ins().icmp(IntCC::SignedLessThan, i, to)
                        };
                        g.b.ins().brif(cond, yes, &[], no, &[]);
                        g.known_facts()
                    },
                    |g| g.learn_range(var, from, to),
                    // A step past the ends of int is past the end of the range too.
                    |g, after| {
                        let i = g.b.use_var(var);
                        let (next, overflow) =
                            if *reverse { g.b.ins().ssub_overflow(i, by) } else { g.b.ins().sadd_overflow(i, by) };
                        let fits = g.b.create_block();
                        g.b.ins().brif(overflow, after, &[], fits, &[]);
                        g.enter(fits);
                        g.b.def_var(var, next);
                    },
                    body,
                );
                self.jump(done, &[]);
                self.enter(done);
                self.forget(known);
            }
            TStmt::ForEach { local, list, body } => {
                let ty = &self.item_type(list);
                let temporary = !is_place(list);
                let list_ty = &list.ty;
                let list = self.expr(list);
                if temporary {
                    // A `return` in the loop has to find it too.
                    let var = self.b.declare_var(types::I64);
                    self.b.def_var(var, list);
                    self.owned.push(vec![Owned { vars: vec![var], ty: list_ty.clone(), may_be_gone: false }]);
                }
                // Nothing in the loop can change this list, so its length stays.
                let len = self.length(list);
                let index = self.b.declare_var(types::I64);
                let zero = self.b.ins().iconst(types::I64, 0);
                self.b.def_var(index, zero);
                let item = self.vars[*local].clone();
                let fields = self.fields(ty);
                self.loop_with(
                    |g, yes, no| {
                        let i = g.b.use_var(index);
                        let cond = g.b.ins().icmp(IntCC::UnsignedLessThan, i, len);
                        g.b.ins().brif(cond, yes, &[], no, &[]);
                        g.known_facts()
                    },
                    |g| {
                        let i = g.b.use_var(index);
                        let address = g.unchecked_address(list, i, ty);
                        let values = match &fields {
                            Some(fields) => g.load_fields(address, fields),
                            None => vec![g.load_item(address, ty)],
                        };
                        for (var, value) in item.iter().zip(values) {
                            g.b.def_var(*var, value);
                        }
                    },
                    |g, _| g.add_one(index),
                    body,
                );
                if temporary {
                    self.free_owned(self.owned.len() - 1);
                    self.owned.pop();
                }
            }
            TStmt::Return(value) => {
                match value {
                    Some(value) if self.out.is_some() => {
                        let out = self.out.expect("checked above");
                        let fields = self.fields(&value.ty).expect("only a struct goes out this way");
                        let values = self.values(value);
                        self.store_fields(out, 0, &values, &fields);
                        self.free_owned(0);
                        self.leave(&[]);
                    }
                    Some(value) => {
                        let value = self.expr(value);
                        self.free_owned(0);
                        self.leave(&[value]);
                    }
                    None => {
                        self.free_owned(0);
                        self.leave(&[]);
                    }
                }
                self.unreachable_from_here();
            }
            TStmt::Fail(error) => {
                let line = self.int(error.line.into());
                let error = self.expr(error);
                let place = self.int(runtime::ERROR_LINE.as_ptr() as i64);
                self.b.ins().store(MemFlagsData::trusted(), line, place, 0);
                self.free_owned(0);
                self.fail_with(error);
                self.unreachable_from_here();
            }
            TStmt::Attempt { call, then, failed } => {
                let (values, error) = self.fallible(call);
                let [good, bad] = [(); 2].map(|()| self.b.create_block());
                self.b.ins().brif(error, bad, &[], good, &[]);
                self.b.set_cold_block(bad);
                let known = self.known_facts();
                self.enter(bad);
                self.given = vec![error];
                self.block(failed);
                let leaves = self.b.is_unreachable();
                let after = self.b.create_block();
                self.jump(after, &[]);
                self.forget(known);
                self.enter(good);
                self.given = values;
                self.statement(then);
                self.jump(after, &[]);
                self.enter(after);
                if !leaves {
                    self.forget(known);
                }
            }
            TStmt::Drop(local) => {
                // A list that a loop uses again in its next round isn't in the block, and stays.
                let var = self.var(*local);
                let block = self.owned.last_mut().expect("there is always an open block");
                if let Some(at) = block.iter().position(|owned| owned.vars[0] == var) {
                    let Owned { vars, ty, may_be_gone } = block.remove(at);
                    let values: Vec<Value> = vars.into_iter().map(|var| self.b.use_var(var)).collect();
                    self.free(&values, &ty, may_be_gone);
                }
            }
            TStmt::Empty(local) => {
                let var = self.var(*local);
                let old = self.b.use_var(var);
                self.free(&[old], &self.locals[*local], true);
                let gone = self.int(0);
                self.b.def_var(var, gone);
            }
            TStmt::Break | TStmt::Continue => {
                let (next, after, outside) = *self.loops.last().expect("the checker requires a loop");
                self.free_owned(outside);
                self.b.ins().jump(if matches!(stmt, TStmt::Break) { after } else { next }, &[]);
                self.unreachable_from_here();
            }
        }
    }

    /// Returns these values, without an error.
    fn leave(&mut self, values: &[Value]) {
        self.give_back();
        let mut values = values.to_vec();
        if self.failure.is_some() {
            values.push(self.int(0));
        }
        self.b.ins().return_(&values);
    }

    /// Returns an error. Nobody looks at the values next to it.
    fn fail_with(&mut self, error: Value) {
        self.give_back();
        let mut values = Vec::new();
        for ty in self.failure.clone().expect("the checker only lets a function that can fail get here") {
            values.push(if ty == types::F64 { self.b.ins().f64const(0.0) } else { self.b.ins().iconst(ty, 0) });
        }
        values.push(error);
        self.b.ins().return_(&values);
    }

    /// Every loop: `condition`, then `before`, the body, `step`, and around again. The
    /// condition is written twice, before the loop and at its end, which saves one jump each
    /// time around. `step` may also leave, by going to the block it is given.
    fn loop_with(
        &mut self,
        condition: impl Fn(&mut Self, Block, Block) -> usize,
        before: impl Fn(&mut Self),
        step: impl Fn(&mut Self, Block),
        body: &[TStmt],
    ) {
        let [start, next, after] = [(); 3].map(|()| self.b.create_block());
        self.owned.push(Vec::new());
        self.keep_lists(body);
        let fixed = std::mem::take(&mut self.fixed);
        let shorter = std::mem::take(&mut self.shorter);
        let both = condition(self, start, after);

        self.b.switch_to_block(start);
        // Otherwise Cranelift only finds out at the end of the loop that these stay the same.
        // Facts from before the loop are only about them: any other variable is a new value here.
        for (var, value) in fixed {
            self.b.def_var(var, value);
        }
        before(self);
        self.loops.push((next, after, self.owned.len()));
        self.block(body);
        self.loops.pop();
        self.jump(next, &[]);

        self.enter(next);
        self.forget(both);
        step(self, after);
        condition(self, start, after);
        self.b.seal_block(start);
        self.enter(after);
        self.forget(both);
        // Such a list stays where it is, so it can be the same value as before the loop.
        for var in shorter {
            let value = self.b.use_var(var);
            self.may_be_shorter(value);
        }
        self.free_owned(self.owned.len() - 1);
        self.owned.pop();
    }

    /// Finds the variables of this loop that make a new list in every round. They hold on to it
    /// until the loop ends, so that the next one can use the same memory.
    fn keep_lists(&mut self, body: &[TStmt]) {
        for stmt in body {
            match stmt {
                TStmt::Let(local, value) if makes_plain_list(value) => {
                    let none = self.int(0);
                    self.b.def_var(self.var(*local), none);
                    self.kept.insert(*local);
                    let kept = Owned { vars: self.vars[*local].clone(), ty: value.ty.clone(), may_be_gone: true };
                    self.owned.last_mut().expect("there is always an open block").push(kept);
                }
                TStmt::If(_, then, otherwise) => {
                    self.keep_lists(then);
                    self.keep_lists(otherwise);
                }
                _ => {}
            }
        }
    }

    /// In a loop from `from` up to `to`, or back.
    fn learn_range(&mut self, var: Variable, from: Value, to: Value) {
        if self.is_natural(self.term(from)) {
            let i = self.b.use_var(var);
            let (term, to) = (self.term(i), self.term(to));
            self.learn(Fact::Natural(term), i);
            self.learn(Fact::Natural(to), i);
            self.learn(Fact::Below(term, to), i);
        }
    }

    fn add_one(&mut self, var: Variable) {
        let value = self.b.use_var(var);
        let next = self.b.ins().iadd_imm_s(value, 1);
        self.b.def_var(var, next);
    }

    // ---- calls and errors

    fn profile_switch(&mut self, index: usize, entering: bool) {
        let next = self.int(index as i64);
        let flag = self.int(i64::from(entering));
        self.call_runtime("profile_switch", &[next, flag]);
    }

    fn call_runtime(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let call = self.call(self.runtime[name], args);
        self.b.inst_results(call).first().copied()
    }

    fn call(&mut self, id: FuncId, args: &[Value]) -> Inst {
        let function = self.module.declare_func_in_func(id, self.b.func);
        self.b.ins().call(function, args)
    }

    fn call_function(&mut self, index: usize, args: &[Value]) -> Vec<Value> {
        let inst = self.call(self.functions[index], args);
        self.calls.push(UserCall { inst, function: index, in_loop: !self.loops.is_empty() });
        self.b.inst_results(inst).to_vec()
    }

    /// Stops the program when `condition` is true. `details` go into the message.
    fn fail_if(&mut self, condition: Value, failure: Failure, line: u32, details: Option<(Value, Value)>) {
        let bad = self.failure(failure, line, details.is_some());
        let good = self.b.create_block();
        let details: Vec<BlockArg> = details.into_iter().flat_map(|(a, b)| [a, b]).map(BlockArg::Value).collect();
        self.b.ins().brif(condition, bad, &details, good, &[]);
        self.enter(good);
    }

    /// Where to go to report a mistake. One line often has many checks, so those of a kind share it.
    fn failure(&mut self, failure: Failure, line: u32, details: bool) -> Block {
        if let Some(known) = self.failures.iter().rev().find(|known| known.0 == failure && known.1 == line) {
            return known.2;
        }
        let bad = self.b.create_block();
        self.b.set_cold_block(bad);
        if details {
            self.b.append_block_param(bad, types::I64);
            self.b.append_block_param(bad, types::I64);
        }
        self.failures.push((failure, line, bad));
        bad
    }

    fn report_failures(&mut self) {
        for (failure, line, bad) in std::mem::take(&mut self.failures) {
            self.enter(bad);
            let failure = self.int(failure as i64);
            let line = self.int(line.into());
            let zero = self.int(0);
            let (a, b) = match *self.b.block_params(bad) {
                [a, b] => (a, b),
                _ => (zero, zero),
            };
            self.call_runtime("fail", &[failure, line, a, b]);
            self.b.ins().trap(TrapCode::unwrap_user(1));
        }
    }

    // ---- lists

    fn item_type(&self, list: &TExpr) -> Type {
        match &list.ty {
            Type::List(item) => (**item).clone(),
            _ => unreachable!("the checker requires a list"),
        }
    }

    fn header(&mut self, list: Value, field: i32) -> Value {
        let flags = MemFlagsData::trusted().with_alias_region(Some(self.headers));
        self.b.ins().load(types::I64, flags, list, field)
    }

    fn length_fact(&self, list: Value) -> Fact {
        let list = self.term(list);
        Fact::Length(list, self.facts.shortened.get(&list).copied().unwrap_or(0))
    }

    fn has_length(&mut self, list: Value, len: Value) {
        self.learn(self.length_fact(list), len);
        self.learn(Fact::Natural(self.term(len)), len);
    }

    fn may_be_shorter(&mut self, list: Value) {
        *self.facts.shortened.entry(self.term(list)).or_default() += 1;
    }

    fn length(&mut self, list: Value) -> Value {
        let fact = self.length_fact(list);
        if let Some(len) = self.known(fact) {
            self.doubt(|g| {
                let real = g.header(list, runtime::LEN);
                g.b.ins().icmp(IntCC::NotEqual, real, len)
            });
            return len;
        }
        let len = self.header(list, runtime::LEN);
        self.has_length(list, len);
        len
    }

    fn set_len(&mut self, list: Value, len: Value) {
        let flags = MemFlagsData::trusted().with_alias_region(Some(self.headers));
        self.b.ins().store(flags, len, list, runtime::LEN);
    }

    fn var(&self, local: usize) -> Variable {
        self.vars[local][0]
    }

    fn set_words(&mut self, local: usize, values: &[Value]) {
        for (i, &value) in values.iter().enumerate() {
            self.b.def_var(self.vars[local][i], value);
        }
    }

    /// A variable gets a value. `Set` frees the one it had before.
    fn store_local(&mut self, local: usize, values: &[Value], ty: &Type, again: bool) {
        if owns(ty, self.shapes) && !self.borrowed.contains(&local) {
            let vars = self.vars[local].clone();
            let may_be_gone = self.moved.contains(&local);
            if again {
                let before: Vec<Value> = vars.iter().map(|&var| self.b.use_var(var)).collect();
                self.free(&before, ty, may_be_gone);
            } else {
                let block = self.owned.last_mut().expect("there is always an open block");
                block.push(Owned { vars, ty: ty.clone(), may_be_gone });
            }
        }
        self.set_words(local, values);
    }

    /// Frees what the blocks from number `from` on own, as they end.
    fn free_owned(&mut self, from: usize) {
        for Owned { vars, ty, may_be_gone } in self.owned[from..].concat().into_iter().rev() {
            let values: Vec<Value> = vars.into_iter().map(|var| self.b.use_var(var)).collect();
            self.free(&values, &ty, may_be_gone);
        }
    }

    /// Frees the lists in a value that has no place any more.
    fn free(&mut self, values: &[Value], ty: &Type, may_be_gone: bool) {
        for (&list, ty) in values.iter().zip(&self.word_types(ty)) {
            if *ty == Type::Text {
                self.for_long_text(list, |g| _ = g.call_runtime("free_text", &[list]));
            }
            let Type::List(item) = ty else { continue };
            let after = may_be_gone.then(|| {
                let [there, after] = [(); 2].map(|()| self.b.create_block());
                self.b.ins().brif(list, there, &[], after, &[]);
                self.enter(there);
                after
            });
            if owns(item, self.shapes) {
                let kind = self.int(tag(ty, self.structs));
                self.call_runtime("free_nested", &[list, kind]);
            } else {
                let size = self.int(self.item_size(item));
                self.call_runtime("free_list", &[list, size]);
            }
            if let Some(after) = after {
                self.jump(after, &[]);
                self.enter(after);
            }
        }
    }

    /// Short texts are all in their handle, so there is nothing to do for them.
    fn for_long_text(&mut self, text: Value, work: impl FnOnce(&mut Self)) {
        let [long, after] = [(); 2].map(|()| self.b.create_block());
        let is_short = self.b.ins().band_imm_u(text, 1);
        self.b.ins().brif(is_short, after, &[], long, &[]);
        self.enter(long);
        work(self);
        self.jump(after, &[]);
        self.enter(after);
    }

    /// Frees a value that was only needed for a moment, unless it belongs to a variable.
    fn free_temporary(&mut self, expr: &TExpr, values: &[Value]) {
        if owns(&expr.ty, self.shapes) && !is_place(expr) {
            self.free(values, &expr.ty, false);
        }
    }

    /// The words of a variable or field that hands its lists over.
    fn hand_over(&mut self, place: &TExpr) -> Vec<Value> {
        let values = self.values(place);
        let vars = match &place.kind {
            TKind::Local(local) => self.vars[*local].clone(),
            TKind::Field(base, field) if let TKind::Local(local) = base.kind => vec![self.vars[local][*field]],
            _ => unreachable!("only a variable or one of its fields moves"),
        };
        for (var, ty) in vars.into_iter().zip(self.word_types(&place.ty)) {
            let gone = match ty {
                Type::List(_) => self.int(0),
                Type::Text => self.int(runtime::NO_TEXT),
                _ => continue,
            };
            self.b.def_var(var, gone);
        }
        values
    }

    /// The types of a struct's fields, or `None` for any other type.
    fn fields(&self, ty: &Type) -> Option<Vec<Type>> {
        match ty {
            Type::Struct(name) => Some(self.structs[name.as_str()].1.fields.iter().map(|(_, ty)| ty.clone()).collect()),
            _ => None,
        }
    }

    /// One type for each machine value.
    fn word_types(&self, ty: &Type) -> Vec<Type> {
        self.fields(ty).unwrap_or_else(|| vec![ty.clone()])
    }

    /// Bytes for one item of a list: a struct takes eight for each field.
    fn item_size(&self, ty: &Type) -> i64 {
        match ty {
            Type::Bool => 1,
            Type::Struct(name) => 8 * self.structs[name.as_str()].1.fields.len() as i64,
            _ => 8,
        }
    }

    fn unchecked_address(&mut self, list: Value, index: Value, ty: &Type) -> Value {
        let size = self.item_size(ty);
        let offset = match size {
            1 => index,
            _ if size.count_ones() == 1 => self.b.ins().ishl_imm_u(index, i64::from(size.trailing_zeros())),
            // The index is inside the list, so this fits.
            _ => self.b.ins().imul_imm_s(index, size),
        };
        let item = self.b.ins().iadd(list, offset);
        self.b.ins().iadd_imm_s(item, i64::from(runtime::ITEMS))
    }

    /// Fields in memory take eight bytes each, a bool too, so that the runtime can show them.
    fn store_fields(&mut self, address: Value, offset: i32, values: &[Value], tys: &[Type]) {
        let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
        for (i, (&value, ty)) in values.iter().zip(tys).enumerate() {
            let value = self.pack(value, ty);
            self.b.ins().store(flags, value, address, offset + 8 * i as i32);
        }
    }

    fn load_fields(&mut self, address: Value, tys: &[Type]) -> Vec<Value> {
        tys.iter().enumerate().map(|(i, ty)| self.load_at(address, 8 * i as i32, ty)).collect()
    }

    /// A copy on the stack, for the runtime to read.
    fn spill(&mut self, values: &[Value], tys: &[Type]) -> Value {
        let size = 8 * values.len() as u32;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
        let address = self.b.ins().stack_addr(types::I64, slot, 0);
        self.store_fields(address, 0, values, tys);
        address
    }

    /// Takes the last item off the list, and gives where it was.
    fn pop(&mut self, list: &TExpr, line: u32) -> Value {
        let ty = self.item_type(list);
        let list = self.expr(list);
        let len = self.length(list);
        let empty = self.b.ins().icmp_imm_s(IntCC::Equal, len, 0);
        self.fail_if(empty, Failure::PopEmpty, line, None);
        let last = self.b.ins().iadd_imm_s(len, -1);
        self.set_len(list, last);
        self.may_be_shorter(list);
        self.has_length(list, last);
        self.unchecked_address(list, last, &ty)
    }

    fn item_address(&mut self, list: Value, index: Value, ty: &Type, line: u32) -> Value {
        let len = self.length(list);
        let inside = Fact::Below(self.term(index), self.term(len));
        // Read as unsigned, a negative index is huge, so one comparison covers both ends.
        let outside = |g: &mut Self| g.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, index, len);
        if self.known(inside).is_some() {
            self.doubt(outside);
        } else {
            let outside = outside(self);
            self.fail_if(outside, Failure::Index, line, Some((index, list)));
            self.learn(inside, index);
            self.learn(Fact::Natural(self.term(index)), index);
        }
        self.unchecked_address(list, index, ty)
    }

    /// The address of `list[index]`, and the list.
    fn place(&mut self, list: &TExpr, index: &TExpr, ty: &Type, line: u32) -> (Value, Value) {
        let (list, from) = (self.expr(list), list);
        let (at, sum) = match self.loose_sum(index).or_else(|| self.loose_difference(index)) {
            Some((at, sum)) if self.known(sum).is_none() => (at, sum),
            fine => {
                let at = fine.map_or_else(|| self.expr_after(index, from, &[list]), |(at, _)| at);
                return (self.item_address(list, at, ty, line), list);
            }
        };
        let len = self.length(list);
        let outside = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, at, len);
        self.check_loose(outside, index, at, sum, Some((list, line)));
        self.learn(Fact::Below(self.term(at), self.term(len)), at);
        (self.unchecked_address(list, at, ty), list)
    }

    /// An index that is a sum, before anyone has checked that it fits. One side is from 0 on, so if
    /// it doesn't fit, it is a negative int here, or a huge one when read as unsigned: outside every
    /// list. So one comparison finds both mistakes. Whoever asks for this has to `check_loose`,
    /// unless the fact that comes with it is known.
    fn loose_sum(&mut self, index: &TExpr) -> Option<(Value, Fact)> {
        let TKind::Binary(Op::Add, a, b) = &index.kind else { return None };
        let natural_leaf = [a, b].map(|side| self.leaf_term(side).map(|term| self.is_natural(term)));
        if !is_simple(a) || !is_simple(b) || natural_leaf == [Some(false); 2] {
            return None;
        }
        // Nothing says that a ready product is from 0 on, so the other side has to be.
        let [l, r] = [a, b].map(|side| self.ready_product(side).unwrap_or_else(|| self.expr(side)));
        let [lt, rt] = [l, r].map(|side| self.term(side));
        let sum = Fact::Fits(Op::Add, lt, rt);
        match self.known(sum) {
            Some(at) => Some((at, sum)),
            None => (self.is_natural(lt) || self.is_natural(rt)).then(|| (self.b.ins().iadd(l, r), sum)),
        }
    }

    /// `list[i - 1]` is the same with a number that is far from the ends of int: a difference that
    /// doesn't fit is huge here.
    fn loose_difference(&mut self, index: &TExpr) -> Option<(Value, Fact)> {
        let TKind::Binary(Op::Sub, a, b) = &index.kind else { return None };
        let TKind::Int(n @ 0..=0xffff_ffff) = b.kind else { return None };
        if !is_simple(a) {
            return None;
        }
        let l = self.expr(a);
        let difference = Fact::Fits(Op::Sub, self.term(l), Term::Int(n));
        let at = self.known(difference).unwrap_or_else(|| self.b.ins().iadd_imm_s(l, -n));
        Some((at, difference))
    }

    /// `l * r`, calculated before a loop. The lowest int if it is too big.
    fn ready_product(&mut self, expr: &TExpr) -> Option<Value> {
        let TKind::Binary(Op::Mul, l, r) = &expr.kind else { return None };
        let [l, r] = [l, r].map(|side| self.leaf_term(side));
        self.known(Fact::Ready(l?, r?))
    }

    /// What a number or variable is, without writing any code.
    fn leaf_term(&mut self, expr: &TExpr) -> Option<Term> {
        match expr.kind {
            TKind::Int(n) => Some(Term::Int(n)),
            TKind::Local(local) => {
                let value = self.b.use_var(self.var(local));
                Some(self.term(value))
            }
            _ => None,
        }
    }

    /// When `wrong`, calculates the index again with every check, and reports the first mistake. With
    /// an `item`, `wrong` means that it is outside of that list.
    fn check_loose(&mut self, wrong: Value, index: &TExpr, at: Value, sum: Fact, item: Option<(Value, u32)>) {
        let [bad, good] = [(); 2].map(|()| self.b.create_block());
        self.b.ins().brif(wrong, bad, &[], good, &[]);
        self.b.set_cold_block(bad);
        self.enter(bad);
        let known = self.known_facts();
        let real = self.expr(index);
        if let Some((list, line)) = item {
            let bad = self.failure(Failure::Index, line, true);
            self.b.ins().jump(bad, &[BlockArg::Value(real), BlockArg::Value(list)]);
        } else {
            self.b.ins().jump(good, &[]);
        }
        self.forget(known);
        self.enter(good);
        if cfg!(debug_assertions) {
            let real = self.expr(index);
            self.doubt(|g| g.b.ins().icmp(IntCC::NotEqual, real, at));
            self.forget(known);
        }
        self.learn(sum, at);
        if item.is_some() {
            self.learn(Fact::Natural(self.term(at)), at);
        }
    }

    fn load_item(&mut self, address: Value, ty: &Type) -> Value {
        self.load_at(address, 0, ty)
    }

    fn load_at(&mut self, address: Value, offset: i32, ty: &Type) -> Value {
        let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
        self.b.ins().load(machine_type(ty), flags, address, offset)
    }

    fn pack(&mut self, value: Value, ty: &Type) -> Value {
        match ty {
            Type::Float => self.b.ins().bitcast(types::I64, MemFlagsData::new(), value),
            Type::Bool => self.b.ins().uextend(types::I64, value),
            _ => value,
        }
    }

    fn bits(&mut self, expr: &TExpr) -> Value {
        let value = self.expr(expr);
        self.pack(value, &expr.ty)
    }

    // ---- expressions

    fn int(&mut self, n: i64) -> Value {
        self.b.ins().iconst(types::I64, n)
    }

    fn expr(&mut self, expr: &TExpr) -> Value {
        self.call_or_value(expr).expect("the checker requires a value")
    }

    /// Every machine value of an expression: one for each field of a struct, otherwise one.
    fn values(&mut self, expr: &TExpr) -> Vec<Value> {
        let Some(fields) = self.fields(&expr.ty) else { return vec![self.expr(expr)] };
        match &expr.kind {
            TKind::Local(local) => self.vars[*local].clone().into_iter().map(|var| self.b.use_var(var)).collect(),
            TKind::Construct(values) => {
                // In the order they were written, each into its own place.
                let mut found = vec![None; fields.len()];
                let held = self.pending.len();
                for (field, value) in values {
                    let word = self.expr(value);
                    self.hold(&[word], &value.ty);
                    found[*field] = Some(word);
                }
                self.pending.truncate(held);
                found.into_iter().map(|value| value.expect("the checker requires every field")).collect()
            }
            TKind::Call(index, args) => self.call_user(*index, args, &expr.ty).0,
            TKind::Given => std::mem::take(&mut self.given),
            TKind::Else(call, other) => self.value_or(call, other),
            TKind::Try(call) => self.value_or_leave(call),
            TKind::Move(inner) => self.hand_over(inner),
            TKind::Copy(inner) => self.copy_of(inner),
            TKind::Index(list, index) => {
                let (address, from) = self.place(list, index, &expr.ty, expr.line);
                let values = self.load_fields(address, &fields);
                self.free_temporary(list, &[from]);
                values
            }
            TKind::Builtin(Builtin::Pop, args) => {
                let address = self.pop(&args[0], expr.line);
                self.load_fields(address, &fields)
            }
            TKind::If(condition, then, otherwise) => {
                let [then_block, else_block, done] = [(); 3].map(|()| self.b.create_block());
                let results = fields.iter().map(|ty| self.b.append_block_param(done, machine_type(ty))).collect();
                let both = self.br_cond(condition, then_block, else_block);
                for (block, side) in [(then_block, then), (else_block, otherwise)] {
                    self.enter(block);
                    let values: Vec<BlockArg> = self.values(side).into_iter().map(BlockArg::Value).collect();
                    self.jump(done, &values);
                    self.forget(both);
                }
                self.enter(done);
                results
            }
            _ => unreachable!("nothing else gives a struct"),
        }
    }

    /// A call that can fail: its values, and the error or 0.
    fn fallible(&mut self, call: &TExpr) -> (Vec<Value>, Value) {
        match &call.kind {
            TKind::Call(index, args) => {
                let (values, error) = self.call_user(*index, args, &call.ty);
                (values, error.expect("the checker asked"))
            }
            TKind::Builtin(builtin, args) => {
                let text = self.expr(&args[0]);
                let slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
                let place = self.b.ins().stack_addr(types::I64, slot, 0);
                let line = self.int(call.line.into());
                let read = if *builtin == Builtin::Int { "read_int" } else { "read_float" };
                let error = self.call_runtime(read, &[text, place, line]).expect("returns an error or 0");
                self.free_temporary(&args[0], &[text]);
                (vec![self.b.ins().stack_load(types::I64, machine_type(&call.ty), slot, 0)], error)
            }
            _ => unreachable!("nothing else can fail"),
        }
    }

    /// `try call`
    fn value_or_leave(&mut self, call: &TExpr) -> Vec<Value> {
        let (values, error) = self.fallible(call);
        let [good, bad] = [(); 2].map(|()| self.b.create_block());
        self.b.ins().brif(error, bad, &[], good, &[]);
        self.b.set_cold_block(bad);
        let known = self.known_facts();
        self.enter(bad);
        if self.failure.is_some() {
            for (values, ty) in self.pending.clone().into_iter().rev() {
                self.free(&values, &ty, false);
            }
            self.free_owned(0);
            self.fail_with(error);
        } else {
            self.call_runtime("stop", &[error]);
            self.b.ins().trap(TrapCode::unwrap_user(1));
        }
        self.forget(known);
        self.enter(good);
        values
    }

    /// Remembers a value while the rest of its statement runs. Whoever asks for this has to cut
    /// `pending` back to how long it was.
    fn hold(&mut self, values: &[Value], ty: &Type) {
        if owns(ty, self.shapes) {
            self.pending.push((values.to_vec(), ty.clone()));
        }
    }

    /// An expression that runs while this statement still needs `before`, which gave `values`.
    fn expr_after(&mut self, expr: &TExpr, before: &TExpr, values: &[Value]) -> Value {
        let held = self.pending.len();
        if !is_place(before) {
            self.hold(values, &before.ty);
        }
        let value = self.expr(expr);
        self.pending.truncate(held);
        value
    }

    /// `call else other`
    fn value_or(&mut self, call: &TExpr, other: &TExpr) -> Vec<Value> {
        let (values, error) = self.fallible(call);
        let [bad, done] = [(); 2].map(|()| self.b.create_block());
        let results = words(&call.ty, self.structs).into_iter().map(|ty| self.b.append_block_param(done, ty)).collect();
        let args = |values: Vec<Value>| values.into_iter().map(BlockArg::Value).collect::<Vec<_>>();
        self.b.ins().brif(error, bad, &[], done, &args(values));
        self.b.set_cold_block(bad);
        let known = self.known_facts();
        self.enter(bad);
        self.free(&[error], &Type::Text, false);
        let other = self.values(other);
        self.jump(done, &args(other));
        self.forget(known);
        self.enter(done);
        results
    }

    /// The values a user function returns: none, one, or the fields of a struct. Then its error, if
    /// it can have one.
    fn call_user(&mut self, index: usize, args: &[TExpr], returns: &Type) -> (Vec<Value>, Option<Value>) {
        let fields = self.fields(returns);
        let slot = fields.as_ref().map(|fields| {
            let data = StackSlotData::new(StackSlotKind::ExplicitSlot, 8 * fields.len() as u32, 3);
            self.b.create_sized_stack_slot(data)
        });
        let mut values: Vec<Value> = slot.map(|slot| self.b.ins().stack_addr(types::I64, slot, 0)).into_iter().collect();
        let mut lent = Vec::new();
        let mut temporary = Vec::new();
        let mut shorter = Vec::new();
        let held = self.pending.len();
        for (i, arg) in args.iter().enumerate() {
            match &arg.kind {
                TKind::Var(list) if self.in_place[index][i] => {
                    let list = self.expr(list);
                    values.push(list);
                    shorter.push(list);
                }
                TKind::Var(place) => values.push(self.lend(place, &mut lent)),
                _ => {
                    let words = self.values(arg);
                    values.extend(&words);
                    if !is_place(arg) {
                        self.hold(&words, &arg.ty);
                    }
                    temporary.push((arg, words));
                }
            }
        }
        self.pending.truncate(held);
        // Arguments belong to the caller. Restore it even for void and recursive calls.
        let mut results = if let Some(caller) = self.profile_caller {
            self.profile_switch(index, true);
            let results = self.call_function(index, &values);
            self.profile_switch(caller, false);
            results
        } else {
            self.call_function(index, &values)
        };
        for list in shorter {
            self.may_be_shorter(list);
        }
        for (place, slot, item) in lent {
            self.take_back(place, slot, item);
        }
        for (arg, words) in temporary {
            self.free_temporary(arg, &words);
        }
        let error = if self.fails[index] { results.pop() } else { None };
        if let (Some(fields), Some(slot)) = (fields, slot) {
            // After an error there is nothing in it, but nobody looks at these then.
            let load = |(i, ty): (usize, &Type)| self.b.ins().stack_load(types::I64, machine_type(ty), slot, 8 * i as i32);
            results = fields.iter().enumerate().map(load).collect();
        }
        (results, error)
    }

    /// The address of a value that a function may change. An item of a list is changed right
    /// where it is. Anything else goes through the stack, and is in `lent` to be taken back.
    fn lend<'e>(&mut self, place: &'e TExpr, lent: &mut Vec<(&'e TExpr, Value, Option<Value>)>) -> Value {
        let address = self.address_in_list(place);
        // A bool that is an item by itself takes one byte, not a whole word.
        if let Some(address) = address && !(place.ty == Type::Bool && matches!(place.kind, TKind::Index(..))) {
            return address;
        }
        let values = match address {
            Some(address) => vec![self.load_item(address, &place.ty)],
            None => self.values(place),
        };
        let tys = self.word_types(&place.ty);
        let slot = self.spill(&values, &tys);
        lent.push((place, slot, address));
        slot
    }

    /// Where an item, or a field of one, is in memory. `None` for a variable.
    fn address_in_list(&mut self, place: &TExpr) -> Option<Value> {
        let (list, index, item, offset) = match &place.kind {
            TKind::Index(list, index) => (list, index, place, 0),
            TKind::Field(base, field) if let TKind::Index(list, index) = &base.kind => (list, index, &**base, 8 * *field as i64),
            _ => return None,
        };
        let (address, _) = self.place(list, index, &item.ty, item.line);
        Some(self.b.ins().iadd_imm_s(address, offset))
    }

    fn take_back(&mut self, place: &TExpr, slot: Value, item: Option<Value>) {
        let tys = self.word_types(&place.ty);
        let values = self.load_fields(slot, &tys);
        match &place.kind {
            TKind::Local(local) => self.set_words(*local, &values),
            TKind::Field(base, field) if let TKind::Local(local) = base.kind => self.b.def_var(self.vars[local][*field], values[0]),
            _ => {
                let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                self.b.ins().store(flags, values[0], item.expect("only an item is left"), 0);
            }
        }
    }

    /// Writes the `var` parameters that live in registers back to the caller.
    fn give_back(&mut self) {
        for (local, lender) in self.lenders.clone() {
            let values: Vec<Value> = self.vars[local].clone().into_iter().map(|var| self.b.use_var(var)).collect();
            let tys = self.word_types(&self.locals[local]);
            self.store_fields(lender, 0, &values, &tys);
        }
    }

    /// The items of a list, one after the other.
    fn all(&mut self, items: &[TExpr]) -> Vec<Vec<Value>> {
        let held = self.pending.len();
        let mut all = Vec::new();
        for item in items {
            let words = self.values(item);
            self.hold(&words, &item.ty);
            all.push(words);
        }
        self.pending.truncate(held);
        all
    }

    /// The words of a new value like the one in this place.
    fn copy_of(&mut self, place: &TExpr) -> Vec<Value> {
        // A list that nobody keeps has to stay until its item is copied.
        let (words, temporary) = match &place.kind {
            TKind::Index(list, index) if !is_place(list) => {
                let (address, from) = self.place(list, index, &place.ty, place.line);
                let tys = self.word_types(&place.ty);
                (self.load_fields(address, &tys), Some((list, from)))
            }
            // Short texts in the program are only a number.
            TKind::Text(text) if text.len() <= 7 => return self.values(place),
            _ => (self.values(place), None),
        };
        let tys = self.word_types(&place.ty);
        let copies = words.into_iter().zip(&tys).map(|(word, ty)| self.copy(word, ty, place.line)).collect();
        if let Some((list, from)) = temporary {
            self.free_temporary(list, &[from]);
        }
        copies
    }

    /// A list of its own with the same items, or one more use of a text. Other values are copies
    /// already.
    fn copy(&mut self, value: Value, ty: &Type, line: u32) -> Value {
        if *ty == Type::Text {
            self.for_long_text(value, |g| _ = g.call_runtime("share_text", &[value]));
        }
        if !matches!(ty, Type::List(_)) {
            return value;
        }
        let kind = self.int(tag(ty, self.structs));
        let line = self.int(line.into());
        self.call_runtime("copy_list", &[value, kind, line]).expect("returns a list")
    }

    /// `None` only for a call that returns nothing.
    fn call_or_value(&mut self, expr: &TExpr) -> Option<Value> {
        Some(match &expr.kind {
            TKind::Int(n) => self.int(*n),
            TKind::Float(n) => self.b.ins().f64const(*n),
            TKind::Bool(b) => self.b.ins().iconst(types::I8, i64::from(*b)),
            TKind::Text(text) => self.int(runtime::written_text(text)),
            TKind::Local(local) => self.b.use_var(self.var(*local)),
            TKind::Move(inner) => self.hand_over(inner)[0],
            TKind::Copy(inner) => self.copy_of(inner)[0],
            TKind::Var(_) => unreachable!("only a call has these, and `call_user` handles them"),
            TKind::Negate(inner) => {
                let value = self.expr(inner);
                if inner.ty == Type::Float {
                    self.b.ins().fneg(value)
                } else {
                    let zero = self.int(0);
                    let (result, overflow) = self.b.ins().ssub_overflow(zero, value);
                    self.fail_if(overflow, Failure::TooBig, expr.line, None);
                    result
                }
            }
            TKind::Not(inner) => {
                let value = self.expr(inner);
                self.b.ins().bxor_imm_u(value, 1)
            }
            TKind::Binary(op @ (Op::And | Op::Or), left, right) => {
                let left = self.expr(left);
                let [more, done] = [(); 2].map(|()| self.b.create_block());
                let result = self.b.append_block_param(done, types::I8);
                let decided = [BlockArg::Value(left)];
                match op {
                    Op::And => self.b.ins().brif(left, more, &[], done, &decided),
                    _ => self.b.ins().brif(left, done, &decided, more, &[]),
                };
                self.enter(more);
                let known = self.known_facts();
                let right = self.expr(right);
                self.jump(done, &[BlockArg::Value(right)]);
                self.forget(known);
                self.enter(done);
                result
            }
            TKind::Binary(op, left, right) => {
                let constant = match right.kind {
                    TKind::Int(n) => Some(n),
                    _ => None,
                };
                let l = self.expr(left);
                let r = self.expr_after(right, left, &[l]);
                if matches!((&left.kind, &right.kind), (TKind::Local(l), TKind::Local(r)) if *op == Op::Rem && self.divided.contains(&(*l, *r))) {
                    self.learn(Fact::DividesToo(self.term(l), self.term(r)), l);
                }
                let value = self.binary(*op, &left.ty, l, r, expr.line, constant);
                // Joining takes the left side over.
                if *op != Op::Add {
                    self.free_temporary(left, &[l]);
                }
                self.free_temporary(right, &[r]);
                value
            }
            TKind::Call(index, args) => return self.call_user(*index, args, &expr.ty).0.first().copied(),
            TKind::Given => return std::mem::take(&mut self.given).first().copied(),
            TKind::Else(call, other) => self.value_or(call, other)[0],
            TKind::Try(call) => return self.value_or_leave(call).first().copied(),
            TKind::Builtin(builtin, args) => return self.builtin(*builtin, args, expr.line),
            TKind::Index(list, index) if let Some(row) = self.known_row(expr) => {
                let [bad, good] = [(); 2].map(|()| self.b.create_block());
                self.b.ins().brif(row, good, &[], bad, &[]);
                self.b.set_cold_block(bad);
                self.enter(bad);
                let known = self.known_facts();
                let list = self.expr(list);
                let index = self.expr(index);
                self.item_address(list, index, &expr.ty, expr.line);
                self.forget(known);
                self.b.ins().trap(TrapCode::unwrap_user(1));
                self.enter(good);
                row
            }
            TKind::Index(list, index) => {
                let (address, from) = self.place(list, index, &expr.ty, expr.line);
                let value = self.load_item(address, &expr.ty);
                self.free_temporary(list, &[from]);
                value
            }
            // Only the field it needs, straight from the list.
            TKind::Field(base, field) if let TKind::Index(list, index) = &base.kind => {
                let (address, from) = self.place(list, index, &base.ty, base.line);
                let value = self.load_at(address, 8 * *field as i32, &expr.ty);
                self.free_temporary(list, &[from]);
                value
            }
            TKind::Field(base, field) => {
                let values = self.values(base);
                if !is_place(base) {
                    // The other fields have no place any more.
                    for (i, ty) in self.word_types(&base.ty).iter().enumerate().filter(|(i, _)| i != field) {
                        self.free(&values[i..=i], ty, false);
                    }
                }
                values[*field]
            }
            TKind::Construct(_) => unreachable!("a struct has several values, which `values` gives"),
            TKind::List(values) if let Some(fields) = self.fields(&self.item_type(expr)) => {
                let (len, zero, line) = (self.int(values.len() as i64), self.int(0), self.int(expr.line.into()));
                // The items run first: they may be calls that take a while or stop the program.
                let rows: Vec<Vec<Value>> = self.all(values);
                let width = self.int(fields.len() as i64);
                let list = self.call_runtime("new_rows", &[len, zero, width, line])?;
                if !rows.is_empty() {
                    for (i, row) in rows.iter().enumerate() {
                        self.store_fields(list, runtime::ITEMS + (8 * fields.len() * i) as i32, row, &fields);
                    }
                }
                list
            }
            TKind::Repeat(value, count) if owns(&value.ty, self.shapes) => {
                let values = self.values(value);
                let tys = self.word_types(&value.ty);
                let fill = self.spill(&values, &tys);
                let count = self.expr_after(count, value, &values);
                let kind = self.int(tag(&value.ty, self.structs));
                let line = self.int(expr.line.into());
                let list = self.call_runtime("new_copies", &[count, fill, kind, line]);
                self.free_temporary(value, &values);
                return list;
            }
            TKind::Repeat(value, count) if let Some(fields) = self.fields(&value.ty) => {
                let values = self.values(value);
                let fill = self.spill(&values, &fields);
                let count = self.expr(count);
                let width = self.int(fields.len() as i64);
                let line = self.int(expr.line.into());
                return self.call_runtime("new_rows", &[count, fill, width, line]);
            }
            TKind::List(_) | TKind::Repeat(..) => {
                self.plain_list(expr, None, false)
            }
            TKind::If(condition, then, otherwise) => {
                if let Some(value) = self.select(condition, then, otherwise) {
                    return Some(value);
                }
                let [then_block, else_block, done] = [(); 3].map(|()| self.b.create_block());
                let result = self.b.append_block_param(done, machine_type(&expr.ty));
                let both = self.br_cond(condition, then_block, else_block);
                for (block, side) in [(then_block, then), (else_block, otherwise)] {
                    self.enter(block);
                    let value = self.expr(side);
                    self.jump(done, &[BlockArg::Value(value)]);
                    self.forget(both);
                }
                self.enter(done);
                result
            }
        })
    }

    /// A list whose items take one machine value each. `again` has a list to use again, or 0. With
    /// `trim` it goes if it is large.
    fn plain_list(&mut self, expr: &TExpr, again: Option<Variable>, trim: bool) -> Value {
        let bytes = self.item_type(expr) == Type::Bool;
        let make = if bytes { "new_bytes" } else { "new_list" };
        let line = self.int(expr.line.into());
        // Only after the items: they may read the old list, or take it away.
        let trimmed = |g: &mut Self| {
            let Some(var) = again else { return g.int(0) };
            let old = g.b.use_var(var);
            if !trim {
                return old;
            }
            let size = g.int(if bytes { 1 } else { 8 });
            g.call_runtime("trim_list", &[old, size]).expect("returns a list or 0")
        };
        match &expr.kind {
            TKind::Repeat(value, count) => {
                let fill = self.bits(value);
                let count = self.expr(count);
                let old = trimmed(self);
                let list = self.call_runtime(make, &[old, count, fill, line]).expect("returns a list");
                self.has_length(list, count);
                list
            }
            TKind::List(values) => {
                let (len, zero) = (self.int(values.len() as i64), self.int(0));
                // The items run first: they may be calls that take a while or stop the program.
                let values = self.all(values).concat();
                let old = trimmed(self);
                let list = self.call_runtime(make, &[old, len, zero, line]).expect("returns a list");
                for (i, value) in values.into_iter().enumerate() {
                    let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                    self.b.ins().store(flags, value, list, runtime::ITEMS + i as i32 * if bytes { 1 } else { 8 });
                }
                list
            }
            _ => unreachable!("only these make a list from its items"),
        }
    }

    fn builtin(&mut self, builtin: Builtin, args: &[TExpr], line: u32) -> Option<Value> {
        match builtin {
            Builtin::Print | Builtin::Str => {
                let values = self.values(&args[0]);
                let value = match self.fields(&args[0].ty) {
                    Some(fields) => self.spill(&values, &fields),
                    None => self.pack(values[0], &args[0].ty),
                };
                let kind = self.int(tag(&args[0].ty, self.structs));
                let text = self.call_runtime(if builtin == Builtin::Print { "print" } else { "to_text" }, &[value, kind]);
                self.free_temporary(&args[0], &values);
                text
            }
            Builtin::Len => {
                let value = self.expr(&args[0]);
                let len = if args[0].ty == Type::Text {
                    self.call_runtime("text_len", &[value]).expect("returns a number")
                } else {
                    self.length(value)
                };
                self.free_temporary(&args[0], &[value]);
                Some(len)
            }
            Builtin::Push => {
                let home = self.address_in_list(&args[0]);
                let list = match home {
                    Some(address) => self.load_item(address, &args[0].ty),
                    None => self.expr(&args[0]),
                };
                let ty = &args[1].ty;
                let values = self.values(&args[1]);
                let fields = self.fields(ty);
                // Write it here while there is room. Only a full list needs the runtime.
                let [room, full, done] = [(); 3].map(|()| self.b.create_block());
                let len = self.length(list);
                let capacity = self.header(list, runtime::CAPACITY);
                let fits = self.b.ins().icmp(IntCC::UnsignedLessThan, len, capacity);
                self.b.ins().brif(fits, room, &[], full, &[]);
                self.b.set_cold_block(full);
                self.enter(room);
                let address = self.unchecked_address(list, len, ty);
                match &fields {
                    Some(fields) => self.store_fields(address, 0, &values, fields),
                    None => {
                        let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                        self.b.ins().store(flags, values[0], address, 0);
                    }
                }
                let longer = self.b.ins().iadd_imm_s(len, 1);
                self.set_len(list, longer);
                self.jump(done, &[]);
                self.enter(full);
                let line = self.int(line.into());
                let moved = match &fields {
                    Some(fields) => {
                        let row = self.spill(&values, fields);
                        let width = self.int(fields.len() as i64);
                        self.call_runtime("push_row", &[list, row, width, line])
                    }
                    None => {
                        let bits = self.pack(values[0], ty);
                        self.call_runtime(if *ty == Type::Bool { "push_byte" } else { "push" }, &[list, bits, line])
                    }
                };
                let moved = moved.expect("returns the list");
                match (&args[0].kind, home) {
                    (_, Some(address)) => {
                        let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                        self.b.ins().store(flags, moved, address, 0);
                    }
                    (TKind::Local(local), _) => self.b.def_var(self.var(*local), moved),
                    (TKind::Field(base, field), _) if let TKind::Local(local) = base.kind => self.b.def_var(self.vars[local][*field], moved),
                    _ => unreachable!("the checker requires a place"),
                }
                self.jump(done, &[]);
                self.enter(done);
                None
            }
            Builtin::Pop => {
                let ty = self.item_type(&args[0]);
                let address = self.pop(&args[0], line);
                Some(self.load_item(address, &ty))
            }
            Builtin::Swap => {
                let ty = self.item_type(&args[0]);
                let list = self.expr(&args[0]);
                let [i, j] = [&args[1], &args[2]].map(|index| self.expr(index));
                let [i, j] = [i, j].map(|index| self.item_address(list, index, &ty, line));
                // A struct moves word by word, whatever its fields hold.
                let words = self.fields(&ty).map_or_else(|| vec![ty.clone()], |fields| vec![Type::Int; fields.len()]);
                let flags = MemFlagsData::trusted().with_alias_region(Some(self.items));
                for (k, word) in words.iter().enumerate() {
                    let offset = 8 * k as i32;
                    let [a, b] = [i, j].map(|address| self.load_at(address, offset, word));
                    self.b.ins().store(flags, b, i, offset);
                    self.b.ins().store(flags, a, j, offset);
                }
                None
            }
            Builtin::Min | Builtin::Max => {
                let [a, b] = [&args[0], &args[1]].map(|arg| self.expr(arg));
                let lower = builtin == Builtin::Min;
                Some(if args[0].ty == Type::Float {
                    if lower { self.b.ins().fmin(a, b) } else { self.b.ins().fmax(a, b) }
                } else {
                    let first = self.compare(if lower { Op::Less } else { Op::Greater }, &Type::Int, a, b);
                    self.b.ins().select(first, a, b)
                })
            }
            Builtin::Abs => {
                let value = self.expr(&args[0]);
                if args[0].ty == Type::Float {
                    return Some(self.b.ins().fabs(value));
                }
                // Only the lowest int has no positive partner.
                let zero = self.int(0);
                let (opposite, overflow) = self.b.ins().ssub_overflow(zero, value);
                self.fail_if(overflow, Failure::TooBig, line, None);
                let negative = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
                Some(self.b.ins().select(negative, opposite, value))
            }
            Builtin::Int => {
                let value = self.expr(&args[0]);
                // These comparisons are also true for NaN.
                let limit = self.b.ins().f64const(-(i64::MIN as f64));
                let high = self.b.ins().fcmp(FloatCC::UnorderedOrGreaterThanOrEqual, value, limit);
                let limit = self.b.ins().f64const(i64::MIN as f64);
                let low = self.b.ins().fcmp(FloatCC::UnorderedOrLessThan, value, limit);
                let outside = self.b.ins().bor(high, low);
                let bits = self.pack(value, &Type::Float);
                self.fail_if(outside, Failure::FloatToInt, line, Some((bits, bits)));
                Some(self.b.ins().fcvt_to_sint_sat(types::I64, value))
            }
            Builtin::Float => {
                let value = self.expr(&args[0]);
                Some(self.b.ins().fcvt_from_sint(types::F64, value))
            }
            Builtin::Sqrt => {
                let value = self.expr(&args[0]);
                Some(self.b.ins().sqrt(value))
            }
            Builtin::Clock => self.call_runtime("clock", &[]),
        }
    }

    /// Both sides have type `ty`. `constant` is the right side when it is a literal int.
    fn binary(&mut self, op: Op, ty: &Type, l: Value, r: Value, line: u32, constant: Option<i64>) -> Value {
        if op.level() == 3 {
            return self.compare(op, ty, l, r);
        }
        match ty {
            Type::Text => self.call_runtime("join", &[l, r]).expect("`join` returns text"),
            Type::Float => match op {
                Op::Add => self.b.ins().fadd(l, r),
                Op::Sub => self.b.ins().fsub(l, r),
                Op::Mul => self.b.ins().fmul(l, r),
                _ => self.b.ins().fdiv(l, r),
            },
            _ if matches!(op, Op::Div | Op::Rem) => {
                let (lt, rt) = (self.term(l), self.term(r));
                // A literal other than 0 and -1 can't fail.
                if !constant.is_some_and(|n| n != 0 && n != -1) {
                    self.fail_unless_known(Fact::NotZero(rt), Failure::DivideByZero, line, |g| g.b.ins().icmp_imm_s(IntCC::Equal, r, 0));
                    if op == Op::Div && !self.is_natural(lt) {
                        self.fail_unless_known(Fact::Divides(lt, rt), Failure::TooBig, line, |g| {
                            let lowest = g.b.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
                            let minus_one = g.b.ins().icmp_imm_s(IntCC::Equal, r, -1);
                            g.b.ins().band(lowest, minus_one)
                        });
                    }
                }
                let result = if constant.is_some() {
                    if op == Op::Div { self.b.ins().sdiv(l, r) } else { self.b.ins().srem(l, r) }
                } else {
                    self.divide(op, l, r)
                };
                if self.is_natural(lt) && self.is_natural(rt) {
                    let term = self.term(result);
                    self.learn(Fact::Natural(term), result);
                    if op == Op::Rem {
                        self.learn(Fact::Below(term, rt), result);
                    }
                }
                result
            }
            _ => {
                let (lt, rt) = (self.term(l), self.term(r));
                let fact = Fact::Fits(op, lt, rt);
                if let Some(result) = self.known(fact) {
                    self.doubt(|g| {
                        let (again, overflow) = g.checked(op, l, r);
                        let other = g.b.ins().icmp(IntCC::NotEqual, again, result);
                        g.b.ins().bor(overflow, other)
                    });
                    return result;
                }
                let (result, overflow) = self.checked(op, l, r);
                self.fail_if(overflow, Failure::TooBig, line, None);
                self.learn(fact, result);
                if op != Op::Sub && self.is_natural(lt) && self.is_natural(rt) {
                    self.learn(Fact::Natural(self.term(result)), result);
                }
                result
            }
        }
    }

    /// Dividing takes several times as long as anything else, so `l / r` and `l % r` share one.
    fn divide(&mut self, op: Op, l: Value, r: Value) -> Value {
        let (lt, rt) = (self.term(l), self.term(r));
        let whole = self.known(Fact::Quotient(lt, rt));
        let natural = self.is_natural(rt);
        let turned = |g: &mut Self| g.b.ins().icmp_imm_s(IntCC::Equal, r, -1);
        if op == Op::Rem {
            let (quotient, by) = match whole {
                Some(quotient) => (quotient, r),
                None if self.known(Fact::DividesToo(lt, rt)).is_none() => return self.b.ins().srem(l, r),
                None => {
                    let by = if natural {
                        r
                    } else {
                        let (turned, one) = (turned(self), self.int(1));
                        self.b.ins().select(turned, one, r)
                    };
                    let quotient = self.b.ins().sdiv(l, by);
                    self.learn(Fact::Halfway(lt, rt), quotient);
                    (quotient, by)
                }
            };
            let product = self.b.ins().imul(quotient, by);
            return self.b.ins().isub(l, product);
        }
        let quotient = match (whole, self.known(Fact::Halfway(lt, rt))) {
            (Some(quotient), _) => quotient,
            (None, Some(quotient)) if natural => quotient,
            (None, Some(quotient)) => {
                let (turned, opposite) = (turned(self), self.b.ins().ineg(l));
                self.b.ins().select(turned, opposite, quotient)
            }
            _ => self.b.ins().sdiv(l, r),
        };
        self.learn(Fact::Quotient(lt, rt), quotient);
        quotient
    }

    /// `l op r`, and whether that is too big.
    fn checked(&mut self, op: Op, l: Value, r: Value) -> (Value, Value) {
        match op {
            Op::Add => self.b.ins().sadd_overflow(l, r),
            Op::Sub => self.b.ins().ssub_overflow(l, r),
            // Adding is quicker than multiplying.
            _ if self.term(l) == Term::Int(2) => self.b.ins().sadd_overflow(r, r),
            _ if self.term(r) == Term::Int(2) => self.b.ins().sadd_overflow(l, l),
            _ => self.b.ins().smul_overflow(l, r),
        }
    }

    fn fail_unless_known(&mut self, fact: Fact, failure: Failure, line: u32, wrong: impl FnOnce(&mut Self) -> Value) {
        if self.known(fact).is_some() {
            return self.doubt(wrong);
        }
        let wrong = wrong(self);
        self.fail_if(wrong, failure, line, None);
        self.learn(fact, wrong);
    }

    fn compare(&mut self, op: Op, ty: &Type, l: Value, r: Value) -> Value {
        match ty {
            Type::Float => {
                let condition = match op {
                    Op::Equal => FloatCC::Equal,
                    Op::NotEqual => FloatCC::NotEqual,
                    Op::Less => FloatCC::LessThan,
                    Op::LessEqual => FloatCC::LessThanOrEqual,
                    Op::Greater => FloatCC::GreaterThan,
                    _ => FloatCC::GreaterThanOrEqual,
                };
                self.b.ins().fcmp(condition, l, r)
            }
            Type::Text => {
                let same = self.call_runtime("same_text", &[l, r]).expect("`same_text` returns 0 or 1");
                let condition = if op == Op::Equal { IntCC::NotEqual } else { IntCC::Equal };
                self.b.ins().icmp_imm_s(condition, same, 0)
            }
            _ => {
                let condition = match op {
                    Op::Equal => IntCC::Equal,
                    Op::NotEqual => IntCC::NotEqual,
                    Op::Less => IntCC::SignedLessThan,
                    Op::LessEqual => IntCC::SignedLessThanOrEqual,
                    Op::Greater => IntCC::SignedGreaterThan,
                    _ => IntCC::SignedGreaterThanOrEqual,
                };
                self.b.ins().icmp(condition, l, r)
            }
        }
    }
}

fn is_leaf(expr: &TExpr) -> bool {
    matches!(expr.kind, TKind::Local(_) | TKind::Int(_))
}

/// Whether a calculation can be written twice: it changes nothing and reads no list.
fn is_simple(expr: &TExpr) -> bool {
    is_leaf(expr) || matches!(&expr.kind, TKind::Binary(Op::Add | Op::Sub | Op::Mul, l, r) if is_simple(l) && is_simple(r))
}

/// The same calculation, written the same way. Only kinds that give the same value each time and
/// change nothing count, so never a call.
fn same(a: &TExpr, b: &TExpr) -> bool {
    match (&a.kind, &b.kind) {
        (TKind::Local(x), TKind::Local(y)) => x == y,
        (TKind::Int(x), TKind::Int(y)) => x == y,
        (TKind::Negate(x), TKind::Negate(y)) => same(x, y),
        (TKind::Field(x, f), TKind::Field(y, g)) => f == g && same(x, y),
        (TKind::Binary(o, x, y), TKind::Binary(p, v, w)) => o == p && same(x, v) && same(y, w),
        (TKind::Index(x, y), TKind::Index(v, w)) => same(x, v) && same(y, w),
        _ => false,
    }
}

// None as the inner value represents a zero offset. The induction variable
// cannot appear in a hoisted operand, even under another multiplication.
fn row_base(index: &TExpr, j: usize) -> Option<Option<&TExpr>> {
    let is_index = |v: &TExpr| matches!(v.kind, TKind::Local(x) if x == j);
    let fixed = |v: &TExpr| matches!(v.kind, TKind::Int(_)) || matches!(v.kind, TKind::Local(x) if x != j);
    if is_index(index) {
        return Some(None);
    }
    let TKind::Binary(Op::Add, a, b) = &index.kind else { return None };
    let base = if is_index(a) { b } else if is_index(b) { a } else { return None };
    match &base.kind {
        TKind::Binary(Op::Mul, x, y) if fixed(x) && fixed(y) => Some(Some(base)),
        _ if fixed(base) => Some(Some(base)),
        _ => None,
    }
}
