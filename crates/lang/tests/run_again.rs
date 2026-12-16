//! One process can run several programs, one after another.

use std::process::Command;

/// Not a test by itself: the second program stops this whole process.
#[test]
#[ignore = "started by the test below"]
fn two_programs() {
    tuktuk_lang::run("first.tuk", "print(\"one\")\nlet started = clock()\nwhile clock() < 0.3 { }").unwrap();
    tuktuk_lang::run("second.tuk", "print(clock() < 0.2)\nlet zero = 0\nprint(1 / zero)").unwrap();
}

#[test]
fn the_second_program_has_its_own_errors_and_clock() {
    let args = ["--exact", "two_programs", "--ignored", "--nocapture"];
    let o = Command::new(std::env::current_exe().unwrap()).args(args).output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(out.contains("one") && out.contains("true"), "{out}");
    assert!(err.contains("second.tuk:3") && err.contains("print(1 / zero)"), "{err}");
    assert_eq!(o.status.code(), Some(1));
}
