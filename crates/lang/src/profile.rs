//! Exclusive accounting on the program's worker. A call site knows both the
//! callee and the caller, so recursion needs no additional profiling stack.
use crate::checker::TProgram;
use std::cell::RefCell;
use std::io::{self, Write};
use std::time::{Duration, Instant};

#[cfg(windows)]
fn cycles() -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
    }
    let mut count = 0;
    // SAFETY: the current-thread pseudo-handle stays on this thread and the
    // output points to a writable u64 for the duration of the call.
    let ok = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut count) };
    (ok != 0).then_some(count)
}

#[cfg(not(windows))]
fn cycles() -> Option<u64> {
    None
}

#[derive(Default)]
struct Row {
    calls: u64,
    cycles: u64,
    wall: Duration,
}

struct Session {
    rows: Vec<Row>,
    active: usize,
    last_wall: Instant,
    last_cycles: Option<u64>,
    cpu_available: bool,
}

impl Session {
    fn charge(&mut self) {
        let now = Instant::now();
        let count = cycles();
        let row = &mut self.rows[self.active];
        row.wall += now.duration_since(self.last_wall);
        if let Some(delta) = self.last_cycles.zip(count).and_then(|(a, b)| b.checked_sub(a)) {
            row.cycles += delta;
        } else {
            self.cpu_available = false;
        }
        self.last_wall = now;
        self.last_cycles = count;
    }
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

pub fn start(program: &TProgram) {
    let mut rows: Vec<_> = program.functions.iter().map(|_| Row::default()).collect();
    rows[program.main].calls = 1;
    SESSION.set(Some(Session {
        rows, active: program.main, last_wall: Instant::now(), last_cycles: cycles(), cpu_available: true,
    }));
}

pub extern "C" fn switch(next: i64, entering: i64) {
    SESSION.with_borrow_mut(|state| {
        let s = state.as_mut().expect("profiling a running program");
        let next = next as usize;
        if next != s.active {
            s.charge();
            s.active = next;
        }
        if entering != 0 {
            s.rows[next].calls += 1;
        }
    });
}

pub fn finish(file: &str, program: &TProgram, names: &[String], check: Duration, jit: Duration) {
    let mut s = SESSION.take().expect("profiling a running program");
    s.charge();
    let total: u64 = s.rows.iter().map(|r| r.cycles).sum();
    let run: Duration = s.rows.iter().map(|r| r.wall).sum();
    let cpu = s.cpu_available && total > 0;
    let mut ids: Vec<_> = (0..s.rows.len()).filter(|&i| s.rows[i].calls != 0).collect();
    ids.sort_by_key(|&i| std::cmp::Reverse(if cpu { s.rows[i].cycles as u128 } else { s.rows[i].wall.as_nanos() }));
    let ms = |t: Duration| t.as_secs_f64() * 1000.0;
    let mut out = io::BufWriter::new(io::stderr().lock());
    let _ = writeln!(out, "Tuktuk profile  {file}");
    let _ = writeln!(out, "Wall ms   parse+check {:.3}   JIT {:.3}   run {:.3}", ms(check), ms(jit), ms(run));
    if cpu {
        let _ = writeln!(out, "CPU % is the share of run cycles on this thread, excluding callees.");
    } else {
        let _ = writeln!(out, "Thread CPU cycles unavailable, sorted by self wall time.");
    }
    let _ = writeln!(out, " CPU %     self cycles   self wall ms        calls    line  function");
    for i in ids {
        let row = &s.rows[i];
        let share = if cpu { format!("{:.2}", 100.0 * row.cycles as f64 / total as f64) } else { "-".into() };
        let count = if cpu { row.cycles.to_string() } else { "-".into() };
        let line = program.functions[i].line;
        let _ = writeln!(out, "{share:>6} {count:>15} {:>14.3} {:>12} {line:>7}  {}", ms(row.wall), row.calls, names[i]);
    }
}
