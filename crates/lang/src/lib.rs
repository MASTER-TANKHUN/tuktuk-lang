//! The Tuktuk language: source text in, native code out.
//!
//! `lexer` -> `parser` (syntax tree) -> `checker` (typed tree) -> `codegen` (Cranelift) -> run,
//! with `runtime` holding the functions that compiled programs call.

mod ast;
mod checker;
mod codegen;
mod error;
mod lexer;
mod memory;
mod ownership;
mod parser;
mod profile;
mod runtime;
mod topics;

pub use checker::BUILTINS as FUNCTIONS;
pub use error::{Error, json_text};
pub use topics::{TOPICS, Topic};

use std::sync::{Mutex, PoisonError};

/// Compiler and program both run on a thread with this much stack. Windows only reserves
/// the addresses; memory is used as the stack actually grows.
const STACK_SIZE: usize = 256 << 20;

/// Finds mistakes without running anything. A mistake in the shape of the code hides the
/// ones after it; otherwise all of them are reported.
pub fn check(source: &str) -> Result<(), Vec<Error>> {
    on_big_stack(|| front_end(source).map(drop))
}

fn front_end(source: &str) -> Result<checker::TProgram, Vec<Error>> {
    check_source(source, None)
}

fn check_source(source: &str, names: Option<&mut Vec<String>>) -> Result<checker::TProgram, Vec<Error>> {
    let program = parser::parse(source).map_err(|error| vec![error])?;
    let typed = checker::check(&program, source)?;
    if let Some(names) = names {
        names.extend(program.functions.into_iter().map(|f| f.name));
        names.push("<main>".into());
    }
    Ok(typed)
}

/// Compiles and runs a program. An error while the program runs is printed with its line,
/// and ends the process with code 1. Programs started from several threads take turns.
pub fn run(file: &str, source: &str) -> Result<(), Vec<Error>> {
    execute(file, source, false)
}

/// Like run, with an exclusive per-function profile printed to stderr on success.
pub fn profile(file: &str, source: &str) -> Result<(), Vec<Error>> {
    execute(file, source, true)
}

fn execute(file: &str, source: &str, profiling: bool) -> Result<(), Vec<Error>> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    on_big_stack(|| {
        let mut names = profiling.then(Vec::new);
        let start = profiling.then(std::time::Instant::now);
        let program = check_source(source, names.as_mut())?;
        let check = start.map(|t| t.elapsed());
        runtime::start(file, source);
        let here = 0u8;
        let lowest = &raw const here as usize - STACK_SIZE + runtime::STACK_RESERVE;
        let start = profiling.then(std::time::Instant::now);
        let compiled = codegen::compile(&program, lowest, profiling);
        if let (Some(names), Some(check), Some(start)) = (names, check, start) {
            let jit = start.elapsed();
            profile::start(&program);
            compiled.run();
            memory::give_back_spares();
            runtime::flush();
            profile::finish(file, &program, &names, check, jit);
        } else {
            // The program can use this memory while it runs.
            drop(program);
            compiled.run();
            memory::give_back_spares();
            runtime::flush();
        }
        runtime::free_written();
        debug_assert_eq!(memory::live(), 0, "every list and text must be freed exactly once");
        Ok(())
    })
}

/// Does everything `run` does except running, so tests can feed it programs that never end.
#[doc(hidden)]
pub fn compile_only(source: &str) -> Result<(), Vec<Error>> {
    on_big_stack(|| front_end(source).map(|program| drop(codegen::compile(&program, 0, false))))
}

fn on_big_stack<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(STACK_SIZE).spawn_scoped(scope, work);
        match thread.expect("the system can't start a thread").join() {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}
