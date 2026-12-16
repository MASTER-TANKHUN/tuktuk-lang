//! The language must be easy to learn, for people and for AI: errors name themselves, explain
//! themselves, and every example in the documentation really works.

use std::process::Command;

struct Output {
    out: String,
    err: String,
    code: i32,
}

fn tuktuk(args: &[&str], name: &str, source: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("tuktuk-learning-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.tuk"), source).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_tuktuk")).args(args).current_dir(&dir).output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    Output {
        out: String::from_utf8(o.stdout).unwrap().replace("\r\n", "\n"),
        err: String::from_utf8(o.stderr).unwrap().replace("\r\n", "\n"),
        code: o.status.code().unwrap(),
    }
}

#[test]
fn every_error_has_a_true_explanation() {
    assert!(tuktuk_lang::TOPICS.len() > 25);
    for topic in tuktuk_lang::TOPICS {
        let wrong = tuktuk(&["run", "app.tuk"], topic.name, topic.wrong);
        assert_eq!(wrong.code, 1, "{}: the wrong example must fail", topic.name);
        let title = format!("error[{}]: ", topic.name);
        assert!(wrong.err.starts_with(&title), "{}: got\n{}", topic.name, wrong.err);
        assert!(wrong.err.contains(&format!("tuktuk explain {}", topic.name)), "{}", wrong.err);
        assert!(wrong.err.contains("help: "), "{}: no help in\n{}", topic.name, wrong.err);

        let right = tuktuk(&["run", "app.tuk"], topic.name, topic.right);
        assert_eq!((right.err.as_str(), right.code), ("", 0), "{}: the right example must work", topic.name);
    }
}

#[test]
fn explain_shows_the_reason_and_both_examples() {
    let o = tuktuk(&["explain", "unknown-name"], "explain", "");
    assert_eq!(o.code, 0);
    for part in ["unknown-name", "Wrong:", "Right:"] {
        assert!(o.out.contains(part), "{}", o.out);
    }
    let list = tuktuk(&["explain"], "explain-all", "");
    assert!(tuktuk_lang::TOPICS.iter().all(|t| list.out.contains(t.name)));
    let typo = tuktuk(&["explain", "unknown-nam"], "explain-typo", "");
    assert_eq!(typo.code, 1);
    assert!(typo.err.contains("unknown-name"), "{}", typo.err);
}

#[test]
fn all_mistakes_are_reported_at_once_without_echoes() {
    let source = "let a = nope\nprint(a + 1)\nlet b: int = \"x\"\nfn f() -> int {\n  let c = 1 + true\n  return c\n}\nprint(b)\nprint(zzz)";
    let o = tuktuk(&["check", "app.tuk"], "all", source);
    let titles: Vec<&str> = o.err.lines().filter(|l| l.contains("--> ")).map(|l| l.trim()).collect();
    assert_eq!(titles, ["--> app.tuk:1:9", "--> app.tuk:3:14", "--> app.tuk:5:11", "--> app.tuk:9:7"], "{}", o.err);
    assert!(o.err.contains("4 mistakes"), "{}", o.err);
}

#[test]
fn json_gives_a_program_everything_in_one_answer() {
    let o = tuktuk(&["check", "--json", "app.tuk"], "json", "let ชื่อ = 1\nprint(\"\\t{ชือ}\")");
    assert_eq!((o.err.as_str(), o.code), ("", 1));
    for part in [
        r#""ok": false"#,
        r#""code": "unknown-name""#,
        r#""message": "`ชือ` isn't defined""#,
        r#""help": "did you mean `ชื่อ`?""#,
        r#""line": 2"#,
        r#""column": 11"#,
        r#""source": "print(\"\\t{ชือ}\")""#,
        r#""why": "#,
        r#""right": "#,
    ] {
        assert!(o.out.contains(part), "missing {part} in\n{}", o.out);
    }
    let o = tuktuk(&["check", "--json", "app.tuk"], "json-ok", "print(1)");
    assert_eq!((o.out.trim(), o.code), (r#"{"ok": true, "errors": []}"#, 0));
}

#[test]
fn runtime_errors_say_what_would_have_worked() {
    let o = tuktuk(&["run", "app.tuk"], "runtime", "let xs = [1, 2, 3]\nprint(xs[3])");
    assert!(o.err.contains("0 to 2"), "{}", o.err);
    let o = tuktuk(&["run", "app.tuk"], "runtime-empty", "let xs: [int] = []\nprint(xs[0])");
    assert!(o.err.contains("empty"), "{}", o.err);
}

/// Every ```tuktuk block in the guide must print exactly the ```output block after it.
#[test]
fn the_guide_is_true() {
    let guide = tuktuk(&["guide"], "guide", "").out;
    let mut examples = 0;
    let mut rest = guide.as_str();
    while let Some((_, after)) = rest.split_once("```tuktuk\n") {
        let (source, after) = after.split_once("```\n").unwrap();
        let after = after.trim_start().strip_prefix("```output\n").expect("an output block follows each example");
        let (expected, after) = after.split_once("```").unwrap();
        let o = tuktuk(&["run", "app.tuk"], &format!("guide{examples}"), source);
        assert_eq!((o.err.as_str(), o.out.as_str()), ("", expected), "in:\n{source}");
        examples += 1;
        rest = after;
    }
    assert!(examples >= 8, "only {examples} examples");
    for (name, ..) in tuktuk_lang::FUNCTIONS {
        assert!(guide.contains(&format!("`{name}(")), "the guide doesn't mention {name}");
    }
}

#[test]
fn check_json_includes_file_errors_and_reuses_line_numbers() {
    let o = tuktuk(&["check", "--json", "missing.tuk"], "missing-json", "print(1)");
    assert_eq!((o.code, o.err.as_str()), (1, ""));
    assert!(o.out.contains(r#""code": "read-file""#));
    let o = tuktuk(&["check", "--json", "app.tuk"], "lines", &"print(nope)\r\n".repeat(2000));
    assert_eq!(o.out.matches(r#""code": "unknown-name""#).count(), 2000);
    assert!(o.out.contains(r#""line": 2000, "column": 7"#));
}
