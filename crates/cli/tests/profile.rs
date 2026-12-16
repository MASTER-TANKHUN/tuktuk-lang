use std::process::{Command, Output};

fn profile(label: &str, source: &str) -> Output {
    let file = std::env::temp_dir().join(format!("profile-{}-{label}.tuk", std::process::id()));
    std::fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tuktuk")).arg("profile").arg(&file).output().unwrap();
    std::fs::remove_file(file).unwrap();
    out
}

#[test]
fn profile_keeps_stdout_and_counts_nested_calls_and_recursion() {
    let output = profile("nested", r#"fn unused() { print(0) }
fn down(i: int) -> int {
    if i == 0 { return 0 }
    return 1 + down(i - 1)
}
fn show(i: int) { print(down(i)) }
show(3)
show(1)"#);
    assert!(output.status.success());
    assert_eq!(output.stdout, b"3\n1\n");
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("self cycles") && !text.contains("unused"), "{text}");
    let mut share = 0.0;
    for (name, calls, line) in [("down", "6", "2"), ("show", "2", "6"), ("<main>", "1", "1")] {
        let row = text.lines().find(|s| s.ends_with(name)).expect("called function");
        let fields: Vec<_> = row.split_whitespace().collect();
        if fields[0] != "-" {
            share += fields[0].parse::<f64>().unwrap();
        }
        assert_eq!(&fields[3..], [calls, line, name], "{row}");
    }
    if !text.contains("cycles unavailable") {
        assert!((99.98..=100.02).contains(&share), "{text}");
    }
}

#[test]
fn profile_preserves_diagnostics_and_exit_codes() {
    for (src, error) in [("print(missing)", "unknown-name"), ("let z = 0\nprint(1 / z)", "divide-by-zero")] {
        let out = profile("error", src);
        assert_eq!(out.status.code(), Some(1));
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(text.contains(error) && !text.contains("Tuktuk profile"), "{text}");
    }
}
