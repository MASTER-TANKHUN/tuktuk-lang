//! Mistakes that were once in Tuktuk itself. Each test keeps one from coming back.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Output {
    out: String,
    err: String,
    code: Option<i32>,
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tuktuk-regressions-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tuktuk(command: &str, dir: &Path, file: &str) -> Output {
    let o = Command::new(env!("CARGO_BIN_EXE_tuktuk")).args([command, file]).current_dir(dir).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap().replace("\r\n", "\n");
    Output { out: text(o.stdout), err: text(o.stderr), code: o.status.code() }
}

#[track_caller]
fn run(name: &str, source: &str) -> Output {
    let dir = folder(name);
    std::fs::write(dir.join("app.tuk"), source).unwrap();
    let o = tuktuk("run", &dir, "app.tuk");
    std::fs::remove_dir_all(dir).unwrap();
    o
}

#[track_caller]
fn prints(name: &str, source: &str, expected: &str) {
    let o = run(name, source);
    assert_eq!((o.err.as_str(), o.out.trim_end(), o.code), ("", expected, Some(0)));
}

/// Exactly these errors, in this order, each given as `code line:column`.
#[track_caller]
fn mistakes(name: &str, source: &str, expected: &[&str]) -> String {
    let o = run(name, source);
    let codes = o.err.lines().filter_map(|l| l.strip_prefix("error[")?.split(']').next());
    let places = o.err.lines().filter_map(|l| l.trim().strip_prefix("--> app.tuk:"));
    let found: Vec<String> = codes.zip(places).map(|(code, place)| format!("{code} {place}")).collect();
    assert_eq!(found, expected, "{}", o.err);
    assert_eq!(o.code, Some(1), "{}", o.err);
    o.err
}

#[test]
fn huge_functions_are_an_error_not_a_panic() {
    let list = |count: usize, item: &dyn Fn(usize) -> String| (0..count).map(item).collect::<Vec<_>>();
    let params = |n| list(n, &|i| format!("a{i}: int")).join(", ");
    let ones = |n| list(n, &|_| "1".into()).join(", ");
    prints("01-most", &format!("fn f({}) -> int {{ return a254 }}\nprint(f({}))", params(255), ones(255)), "1");
    let o = run("01-params", &format!("fn f({}) -> int {{ return 1 }}\nprint(f({}))", params(65_537), ones(65_537)));
    assert!(o.code == Some(1) && o.err.starts_with("error[too-complex]"), "{:.500}", o.err);

    let vars = list(66_000, &|i| format!("var a{i} = 0\n")).concat();
    let changes = list(66_000, &|i| format!("a{i} += 1\n")).concat();
    let o = run("01-variables", &format!("{vars}for i in 0..2 {{\n{changes}}}\nprint(a0)"));
    assert!(o.code == Some(1) && o.err.starts_with("error[too-complex]"), "{:.500}", o.err);
}

#[test]
fn build_never_replaces_the_source() {
    let dir = folder("02");
    let source = "print(\"mine\")";
    for name in ["victim.exe", "victim.EXE", "victim.Exe"] {
        std::fs::write(dir.join(name), source).unwrap();
        let o = tuktuk("build", &dir, name);
        // Elsewhere programs have no ending, so these names are safe there.
        if cfg!(windows) {
            assert_eq!(o.code, Some(1), "{name}");
            assert!(o.err.contains("its own source"), "{}", o.err);
        }
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), source, "{name}");
        std::fs::remove_file(dir.join(name)).unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_build_leaves_nothing_behind() {
    let dir = folder("02-failed");
    std::fs::write(dir.join("app.tuk"), "print(1)").unwrap();
    // A folder is in the way, so the finished program can't get its name.
    std::fs::create_dir(dir.join(format!("app{}", std::env::consts::EXE_SUFFIX))).unwrap_or_default();
    if cfg!(windows) {
        let o = tuktuk("build", &dir, "app.tuk");
        assert_eq!(o.code, Some(1), "{}", o.out);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "only the source and the folder");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn whole_numbers_never_change_meaning_silently() {
    let help = mistakes("03-divide", "let half: float = 1 / 2", &["type-mismatch 1:19"]);
    assert!(help.contains("1.0 / 2"), "{help}");
    mistakes("03-rest", "let x: float = 5 % 2", &["type-mismatch 1:16"]);
    mistakes("03-variable", "let a = 1\nlet y: float = a + 2", &["type-mismatch 2:16"]);
    mistakes("03-argument", "print(sqrt(9 / 2))", &["type-mismatch 1:12"]);
    mistakes("03-compound", "var x = 1.5\nx += 1 / 2", &["mixed-types 2:1"]);
    // A float can't hold these exactly.
    mistakes("03-big", "let x: float = 9007199254740993", &["type-mismatch 1:16"]);
    let help = mistakes("03-int", "print(int(9223372036854775807))", &["type-mismatch 1:11"]);
    assert!(help.contains("already an int"), "{help}");
    prints("03-right", "let a: float = 3\nlet b: float = -3\nprint(a / 2)\nprint(b)\nprint(1 / 2)\nprint(1.0 / 2)\nprint(2 * 1.5)\nlet xs: [float] = [1, 2.5]\nprint(xs)\nprint(sqrt(16))\nprint(float(9007199254740993))", "1.5\n-3.0\n0\n0.5\n3.0\n[1.0, 2.5]\n4.0\n9007199254740992.0");
}

#[test]
fn a_loop_visits_the_items_the_list_had_at_the_start() {
    prints("04", "var xs = [1, 2]\nlet start = xs\nfor x in start {\n  push(xs, x * 10)\n  xs[1] = 7\n  print(x)\n}\nprint(xs)", "1\n2\n[1, 7, 10, 20]");
}

#[test]
fn a_mistake_in_a_block_hides_nothing_outside_it() {
    mistakes("06", "if true {\n  let x = nope\n  print(x)\n}\nprint(x)", &["unknown-name 2:11", "unknown-name 5:7"]);
    // The inner `x` is broken, so nothing is known about it, whatever the outer one is.
    mistakes("06-inner", "let x = 1\nif true {\n  let x = nope\n  print(x + \"a\")\n}", &["unknown-name 3:11"]);
}

#[test]
fn a_second_definition_is_one_mistake() {
    mistakes("07", "let x = 1\nlet x = \"hi\"\nprint(x + 1)\nprint(x + \"a\")", &["already-defined 2:5"]);
    mistakes("07-param", "fn f(a: int, a: text) {\n  print(a + 1)\n  print(a + \"a\")\n}", &["already-defined 1:14"]);
}

#[test]
fn small_mistakes_stay_fixed() {
    mistakes("09a", "var x = 1\n(((x))) = 5", &["bad-target 2:4"]);
    mistakes("09b", "print(\"{1 # comment}\")", &["bad-text 1:8"]);
    prints("09b-hash", "print(\"# {1}\") # comment", "# 1");
    prints("09c", r#"print(["a\"b", "line1\nline2", "c\\d\te", "ที่"])"#, r#"["a\"b", "line1\nline2", "c\\d\te", "ที่"]"#);
    let shown = mistakes("09d", "var x = 1\nx += \"hi\"", &["mixed-types 2:1"]);
    assert!(shown.contains("| ^^^^^^^^^\n"), "{shown}");
    let shown = mistakes("09e", "fn print() { }", &["already-defined 1:4"]);
    assert!(!shown.contains("drop `let`"), "{shown}");
    let shown = mistakes("09e-twice", "fn a() { }\nfn a() { }", &["already-defined 2:4"]);
    assert!(!shown.contains("drop `let`"), "{shown}");
    let shown = mistakes("09e-float", "print(1.0e500)", &["number-too-big 1:7"]);
    assert!(!shown.contains("1.0e30"), "{shown}");
    for (name, source) in [("09f-nan", "let z = 0.0\nprint(int(z / z))"), ("09f-inf", "let z = 0.0\nprint(int(1.0 / z))")] {
        let shown = mistakes(name, source, &["result-too-big 2"]);
        assert!(!shown.contains("use float"), "{shown}");
        assert_eq!(shown.contains("isn't a number"), name == "09f-nan", "{shown}");
    }
}

#[test]
fn checking_time_grows_with_the_file_not_its_square() {
    let dir = folder("10");
    std::fs::write(dir.join("app.tuk"), format!("var x = 1\n{}", "x = x + 1 - 1\n".repeat(10_000))).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(tuktuk("check", &dir, "app.tuk").code, Some(0));
    let seconds = start.elapsed().as_secs_f64();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(seconds < 5.0, "{seconds:.1} s for 10,000 lines");
}

#[test]
fn a_text_built_in_pieces_is_not_copied_for_each_one() {
    let start = std::time::Instant::now();
    prints("pieces", "var s = \"\"\nfor i in 0..200_000 { s += \"piece number {i % 10}; \" }\nprint(len(s))", "3200000");
    let seconds = start.elapsed().as_secs_f64();
    assert!(seconds < 5.0, "{seconds:.1} s for 200,000 pieces");
}

#[test]
fn typed_list_storage_survives_growth_and_copies() {
    prints("widths", r#"
var flags = [true; 9]
var rows = [flags, [false, true]]
for i in 0..200 { push(rows[0], i % 2 == 0) }
flags[8] = false
var total = 0
for f in flags { if f { total += 1 } }
print(total)
print(rows[1])
var x = [1.5, -0.0]
push(x, 2.25)
x[0] *= x[2]
print(x)"#, "8\n[false, true]\n[3.375, -0.0, 2.25]");
    mistakes("bad-byte-count", "let x = [false; -1]", &["bad-list-size 1"]);
}

#[test]
fn conditions_short_circuit_across_loop_edges() {
    prints("branches", r#"
fn tick(var c: int) -> bool { c += 1; return c < 4 }
var c = 0
while not (false or not tick(var c)) {
  if c == 1 or false and 1 / 0 == 2 { continue }
  print(c)
}
print(c)"#, "2\n3\n4");
}

#[test]
fn recursive_inline_preserves_call_arguments_and_error_lines() {
    prints("self-inline", "fn f(n: int) -> int { if n < 2 { return n }; return f(n - 1) + f(n - 2) }\nprint(f(15))", "610");
    mistakes("self-fails", "fn f(n: int) -> int {\nif n == 0 { return 1 / n }\nreturn f(n - 1)\n}\nprint(f(2))", &["divide-by-zero 2"]);
}

#[test]
fn conditional_arithmetic_checks_only_the_chosen_line() {
    let prior = "let big = 9223372036854775807\nvar v = 0\nif big > 0 { v = (big -\n  1) * 0 + (1 +\n  big) } else { v = 1 }\nprint(v)";
    mistakes("line", prior, &["result-too-big 4"]);
    let step = "if x % 2 == 0 { x = x / 2 } else { x = (3 * x\n + 1) }\nprint(x)";
    prints("even-negative", &format!("var x = -9223372036854775807 - 1\n{step}"), "-4611686018427387904");
    mistakes("odd-big", &format!("var x = 3074457345618258603\n{step}"), &["result-too-big 2"]);
    prints("wrap", "var a = -8\nif a < 0 { a += 10 }\nif a >= 2 { a -= 2 }\nprint(a)", "0");
    mistakes("no-proof", "var a = 9223372036854775807\nif a >= 2 { a -= -1 }", &["result-too-big 2"]);
}

#[test]
fn row_loops_check_aliases_tails_and_first_failure() {
    prints("row", r#"
var d = [0.0; 19]
let s = [1.5; 19]
for j in 1..19 { d[j] += 2.0 * s[j] }
for j in 0..18 { d[1 + j] += 1.0 * d[j] }
print(d[18])
for j in -2..3 { d[2 + j] -= 1.0 * d[12 + j] }
print(d[0])
let m = 9223372036854775807
for j in 1..1 { d[m * 2 + j] -= 2.0 * s[j] }
for j in 1..2 { d[0 * j + j] += 1.0 * s[j] }
print(d[1])"#, "54.0\n-30.0\n-28.5");
    mistakes("row-end", "var a = [1.0; 4]\nfor j in 0..6 { a[j] -= 2.0 * a[2 + j] }", &["index-out-of-range 2"]);
    mistakes("row-overflow", "let m = 9223372036854775807\nvar a = [1.0]\nfor j in 0..1 { a[m * 2 + j] += 1.0 * a[j] }", &["result-too-big 3"]);
}

#[test]
fn row_loops_take_one_row_of_a_list_of_lists() {
    let rows = "var m = [[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 7.0, 8.0], [9.0, 10.0, 11.0, 12.0]]\nlet r = 2\nlet bad = -1";
    // Another row, the same row with overlap (one item after another), and a row that moves with j.
    prints("rows", &format!("{rows}
for j in 1..4 {{ m[r][j] -= 2.0 * m[0][j] }}
for j in 0..3 {{ m[1][1 + j] += 1.0 * m[1][j] }}
for j in 0..3 {{ m[j][j] -= 1.0 * m[2][j] }}
for k in 0..3 {{ m[k][k] += 0.5 * m[1][k] }}
for j in 0..0 {{ m[bad][j] -= 1.0 * m[0][j] }}
print(m)"), "[[-5.5, 2.0, 3.0, 4.0], [5.0, 7.5, 18.0, 26.0], [9.0, 6.0, 9.0, 4.0]]");
    mistakes("row-outside", &format!("{rows}\nfor j in 0..2 {{ m[0][j] += 1.0 * m[bad][j] }}"), &["index-out-of-range 4"]);
    mistakes("row-dst-outside", &format!("{rows}\nfor j in 0..2 {{ m[3][j] += 1.0 * m[0][j] }}"), &["index-out-of-range 4"]);
}

#[test]
fn adjacent_updates_preserve_failures_and_effects() {
    prints("adjacent", "var x = 1_000\nx = x + x * 2\nx /= 3\nprint(x)\nx += 2\nprint(x)", "1000\n1002");
    prints("called", "fn f() -> int { print(7); return 2 }\nvar a = 1\na = f()\na += 1\nprint(a)", "7\n3");
    mistakes("early-failure", "var a = 1\na += 9223372036854775807\na -= 1", &["result-too-big 2"]);
    mistakes("zero-div", "var a = 0\na = 1 / a\na = 4", &["divide-by-zero 2"]);
    prints("rewind", "if true { print(1) }\n\nprint(2)\nif false { print(3) }\n\nelse { print(4) }", "1\n2\n4");
}

#[cfg(windows)]
#[test]
fn long_thai_filename_has_room_for_build_temp() {
    let dir = folder("long-thai");
    let name = format!("{}.tuk", "ท".repeat(249));
    std::fs::write(dir.join(&name), "print(1)").unwrap();
    let o = tuktuk("build", &dir, &name);
    assert_eq!(o.code, Some(0), "{}", o.err);
    assert!(dir.join(name).with_extension("exe").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inline_text_keeps_utf8_and_long_text_handles() {
    prints("short-text", r#"
var texts = ["", "กข!", "กขค", "1234567", "12345678"]
for i in 0..1000 { push(texts, "ข้อความ {i}") }
print(texts[2] == "ก" + "ขค")
print(len(texts[1]))
print(texts[4])
print(str(-999999) + str(9999999))
print(str(-1000000) + str(10000000))
print(texts[1004])"#, "true\n3\n12345678\n-9999999999999\n-100000010000000\nข้อความ 999");
    prints("short-zero", "print(len(\"a\0b\"))\nprint(\"a\0b\" == \"a\")", "3\nfalse");
}

#[test]
fn loop_buffers_reset_every_element_and_keep_distinct_slots() {
    prints("temporary-lists", r#"
var total = 0
for i in 0..12 {
  var xs = [i; i % 4]
  var flags = [i % 2 == 0; 5]
  var ys = [float(i); 3]
  if len(xs) > 0 {
    for x in xs { total += x }
    xs[0] = -999
  }
  if flags[0] { total += 100 }
  flags[0] = false
  total += int(ys[0])
  ys[0] = -100.0
}
print(total)"#, "780");
    prints("nested-buffers", r#"
var x = 0
for i in 0..5 {
  let a = [i; 4]
  for j in 0..3 {
    var b = [j; 4]
    b[1] += a[2]
    x += b[1]
  }
  x += a[2]
}
print(x)"#, "55");
}

#[test]
fn loop_buffers_keep_escaping_and_growing_lists_independent() {
    prints("list-history", r#"
fn remember(var history: [[int]], row: [int]) { push(history, row) }
var history: [[int]] = []
for k in 0..3 {
  let a = [k; 2]
  push(history, a)
  let b = [k + 10; 1]
  let alias = b
  push(history, alias)
  let c = [k + 20; 1]
  remember(var history, c)
  var d = [k; 0]
  push(d, k + 30)
  push(history, d)
}
history[0][0] = 9
print(history)"#, "[[9, 0], [10], [20], [30], [1, 1], [11], [21], [31], [2, 2], [12], [22], [32]]");
    prints("recursive-buffer", r#"
fn f(i: int) -> int {
  for k in 0..1 {
    let row = [i; 2]
    if i == 0 { return 0 }
    let n = f(i - 1)
    return row[1] + n
  }
  return -1
}
print(f(10))"#, "55");
}

#[test]
fn a_list_in_a_loop_starts_afresh_wherever_the_last_one_went() {
    prints("rounds", r#"
fn change(var l: [int], i: int) { if i % 3 == 0 { l = [i] } else { push(l, i) } }
fn early(n: int) -> int {
  for i in 0..9 {
    if i == n { return i }
    for k in 0..2 {
      var row = [i; n]
      push(row, k)
      if len(row) + i == 6 { return row[0] * 100 }
      if k == i { break }
    }
  }
  return -1
}
var kept: [[int]] = []
var flags: [[bool]] = []
for i in 0..6 {
  var a = [i, i + 1]
  var b: [int] = []
  var c = [i % 2 == 0; 12 - 2 * i]
  for k in 0..3 * (5 - i) { push(b, k) }
  change(var a, i)
  if i % 2 == 0 { push(kept, a); push(flags, c) } else { push(b, -1) }
  if i == 4 { continue }
  if i > 2 { var d = [0.5; i]; d[0] += float(len(b)); print("{a} {d}") }
}
print("{kept} {len(flags[0])} {len(flags[2])} {flags[2][3]}")
print("{early(0)} {early(2)} {early(5)} {early(8)}")"#, "[3] [7.5, 0.5, 0.5]\n[5, 6, 5] [1.5, 0.5, 0.5, 0.5, 0.5]\n[[0], [2, 3, 2], [4, 5, 4]] 12 4 true\n0 2 0 8");
}

#[test]
fn loop_buffer_preserves_evaluation_order_and_failure_sites() {
    prints("buffer-evaluation", r#"
fn say(n: int) -> int { print(n); return n }
for i in 0..0 { let a = [say(7); -1] }
for i in 0..3 {
  if i == 1 { continue }
  let a = [say(i); say(1)]
  print(a[0])
}"#, "0\n1\n0\n2\n1\n2");
    mistakes("bad-buffer", "for i in 0..4 {\nlet a = [1; 1 - i]\nprint(len(a))\n}", &["bad-list-size 2"]);
    mistakes("buffer-bounds", "for i in 0..2 {\nlet a = [3; 2-i]\nprint(a[1])\n}", &["index-out-of-range 3"]);
}

#[test]
fn invalid_list_sizes_stop_at_the_original_line() {
    mistakes("negative-list", "let n = -1\nlet a = [true; n]\nprint(len(a))", &["bad-list-size 2"]);
    mistakes("oversize-list", "let a = [0; 9223372036854775807]\nprint(len(a))", &["bad-list-size 1"]);
    mistakes("oversize-loop", "for i in 0..2 {\nlet a = [0; i * 9223372036854775807]\nprint(len(a))\n}", &["bad-list-size 2"]);
}

#[test]
fn a_replaced_list_stays_while_the_new_one_reads_it() {
    prints("replaced", r#"
fn twice(l: [int]) -> [int] { var out: [int] = []; for x in l { push(out, 2 * x) }; return out }
fn wrap(l: [int]) -> [[int]] { return [l, twice(l)] }
fn again(var l: [int], other: [int]) { l = twice(other); l = [l[1], len(l)]; push(l, 7) }
var a = [1, 2, 3]
let b = [5, 6]
a = twice(b)
print(a)
a = twice(a)
print(a)
a = [a[1], a[0], len(a)]
print(a)
a = [len(a) + a[0]; len(a) - 1]
print(a)
let name = a
a = [name[0] + 1; len(name) + 1]
print(a)
var rows = wrap(a)
let part = rows[1]
rows = wrap(part)
print(rows)
rows = if len(rows) == 2 { [rows[1]] } else { wrap(b) }
print(rows)
again(var a, b)
print(a)
for i in 0..4 {
  if i == 2 { a = [] } else { a = twice(a) }
  push(a, i)
}
print(a)
var big = [3; 600_000]
big = [big[599_999]; 2]
big = twice(big)
print(big)"#, "[10, 12]\n[20, 24]\n[24, 20, 2]\n[27, 27]\n[28, 28, 28]\n[[56, 56, 56], [112, 112, 112]]\n[[112, 112, 112]]\n[12, 2, 7]\n[4, 3]\n[6, 6]");
}

#[test]
fn a_row_read_in_a_loop_follows_every_change() {
    prints("rows-in-loops", r#"
fn grow(var m: [[int]], r: int) { for i in 0..40 { push(m[r], i) } }
fn next(var r: int) { r = (r + 1) % 3 }
fn sum(m: [[int]], r: int, n: int) -> int { var s = 0; for j in 0..n { s += m[r][j] }; return s }
var m = [[1, 2], [3, 4], [5, 6]]
var r = 0
var seen: [int] = []
for i in 0..3 { push(seen, m[r][0]); swap(m, 0, 2) }
for i in 0..3 { push(seen, m[r][1]); m[r] = [i, i * 10] }
for i in 0..3 { push(seen, len(m[r])); push(m[r], i) }
for i in 0..60 { push(m[r], i); if i % 30 == 29 { push(seen, m[r][i]) } }
for i in 0..2 { push(seen, len(m[1])); grow(var m, 1) }
for i in 0..4 { push(seen, m[r][1]); next(var r) }
while r < 2 { push(seen, m[r][0]); r += 1 }
print(seen)
r = 0
for i in 0..2 { for j in 0..2 { m[r][j] += m[1][j] }; r += 1 }
print("{m[0][0]} {m[0][1]} {m[1][0]} {m[1][1]} {sum(m, 1, 5)}")
var steps = 0
for i in 0..3 {
  let old = m
  m = [[i, steps], [steps, i]]
  for j in 0..2 { steps += old[1][j] + m[0][j] }
}
print(steps)
let far = 9
for i in 0..0 { steps += m[far][i] }
for i in 0..3 { if i > 5 { steps += m[far][i] } }
print(steps)
var out: [int] = []
for i in 0..3 {
  push(out, m[1][0])
  if i > 0 { if i == 1 { m[1] = [70, 71] } else { for k in 0..2 { swap(m, k, 1) } } }
  for k in 0..2 { push(out, m[1][k]); if k == 0 { m[1] = [i, k + 80] } }
}
for i in 0..2 { push(out, m[0][0]) }
m[0] = [500]
push(out, m[0][0])
for i in 0..2 { push(out, m[0][0]) }
var k = 0
while k < 3 and m[0][0] >= 500 { m[0] = [m[0][0] + 1]; k += 1 }
print("{out} {k} {m[0]}")"#, "[1, 5, 1, 6, 0, 10, 2, 3, 4, 24, 54, 2, 42, 20, 4, 2, 20, 3]\n5 24 6 8 17\n75\n75\n[29, 29, 80, 0, 70, 80, 1, 2, 80, 1, 1, 500, 500, 500] 3 [503]");
    // A row that was there once: its address is still in memory, just past the end.
    mistakes("bad-row", "var m = [[1], [2], [3]]\nlet far = 2; let last = pop(m); var s = 0\nfor i in 0..3 {\ns += len(last)\nif i == 1 { s += m[far][0] }\n}", &["index-out-of-range 5"]);
    mistakes("bad-row-number", "let m = [[1], [2]]\nvar s = 0\nwhile s < 5 {\ns += m[0][0]\nif s > 2 {\ns += len(m[7])\n}\n}", &["index-out-of-range 6"]);
}

#[test]
fn counting_only_fails_when_it_counts() {
    let top = "let top = 9223372036854775807\nlet low = -top - 1\nlet yes = true\n";
    prints("count", &format!("{top}var a = top\nvar b = low\nvar c = 5\nvar d = 5\nif not yes {{ a += 1 }}\nif not yes {{ b -= 1 }}\nif yes {{ c += -7 }}\nfor i in 0..10 {{ if i % 3 == 1 {{ d -= 2 }} }}\nprint(\"{{a}} {{b}} {{c}} {{d}}\")"), "9223372036854775807 -9223372036854775808 -2 -1");
    mistakes("count", &format!("{top}var a = top\nif yes {{\na += 1\n}}"), &["result-too-big 6"]);
    mistakes("count", &format!("{top}var a = low\nif yes {{\na -= 1\n}}"), &["result-too-big 6"]);
    mistakes("count", &format!("{top}var a = 1\nlet xs = [1]\nif xs[a] > 0 {{\na += 1\n}}"), &["index-out-of-range 6"]);
    // After an `and`, the last part only runs when the ones before it are true.
    let find = "fn next(xs: [int], i: int) -> int { var at = i; if at + 1 < len(xs) and xs[at] >= 0 and xs[at + 1] < xs[at] { at += 1 }; return at }\nlet xs = [5, 3, 4, -1, 0]\n";
    prints("counting", &format!("{find}for i in 0..5 {{ print(next(xs, i)) }}"), "1\n1\n3\n3\n4");
    mistakes("counting", &format!("{find}print(next(xs, -1))"), &["index-out-of-range 1"]);
    mistakes("counting", "var n = 9223372036854775806\nfor i in 0..5 {\nif i > 1 and i % 2 == 0 { n += 1 }\n}", &["result-too-big 3"]);
    // What the skipped part checked isn't known afterwards.
    mistakes("counting", "let xs = [1]\nvar n = 0\nif len(xs) > 1 and xs[5] > 0 { n += 1 }\nprint(xs[5])", &["index-out-of-range 4"]);
}

/// Compiled code remembers what it has calculated and checked. In a debug build it also stops when
/// it remembers something wrong.
#[test]
fn what_was_checked_once_is_forgotten_when_it_changes() {
    let cut = "fn cut(var l: [int]) { pop(l) }\nfn drain(var l: [int], n: int) { for i in 0..n { cut(var l) } }\n";
    // A list gets shorter in a loop, in one side of an `if`, or in a function, without moving.
    for change in ["pop(xs)", "cut(var xs)", "drain(var xs, 1)", "for i in 0..1 { pop(xs) }", "for i in 1..len(xs) step 9 { cut(var xs) }", "if n > 2 { pop(xs) }", "if n < 2 { } else { cut(var xs) }", "while len(xs) > 2 { pop(xs) }", "for i in 0..3 { if i == 1 { pop(xs); break } }"] {
        mistakes("shorter", &format!("{cut}let n = 3\nvar xs = [7; n]\nvar s = xs[2] + xs[n - 1]\n{change}\nprint(len(xs))\ns += xs[1]\ns += xs[2]"), &["index-out-of-range 9"]);
        prints("shorter", &format!("{cut}let n = 3\nvar xs = [7; n]\nvar s = len(xs)\nfor i in 0..len(xs) {{ s += xs[i] }}\n{change}\nfor i in 0..len(xs) {{ s += xs[i] }}\nprint(\"{{s}} {{len(xs)}}\")"), "38 2");
    }
    // The next round of a loop looks again.
    mistakes("round", &format!("{cut}var xs = [1, 2, 3]\nvar s = 0\nfor i in 0..3 {{\ns += xs[1]\ncut(var xs)\n}}"), &["index-out-of-range 6"]);
    // Another list with the same length, and one that takes the name over.
    prints("same", "let n = 4\nvar a = [1; n]\nvar b = [2; n]\nvar s = 0\nfor i in 0..n { s += a[i] * b[i]; b[i] = i }\na = b\npop(b)\nfor i in 0..n { s += a[i] }\na = [5]\nfor i in 0..len(a) { s += a[i] }\nprint(\"{s} {a} {b}\")", "19 [5] [0, 1, 2]");
    mistakes("same", "let n = 4\nvar a = [1; n]\nvar b = [2; n]\nlet i = n - 1\nprint(a[i] + b[i])\npop(b)\nprint(a[i])\nprint(b[i])", &["index-out-of-range 8"]);
    // Only some of the ways to a place have been through a check or a calculation.
    let top = "let top = 9223372036854775807\nlet xs = [1, 2]\nfn no() -> bool { return false }\n";
    for (code, line) in [("if no() and top + 1 > 0 { print(1) }\nprint(top + 1)", 5), ("if not no() or top + 1 > 0 { print(1) }\nprint(top + 1)", 5), ("let a = no() and xs[5] > 0\nprint(xs[5])", 5), ("print(if no() { top + 1 } else { 0 })\nprint(top + 1)", 5), ("if no() { print(xs[5]) } else { print(2) }\nprint(xs[5])", 5), ("for i in 0..0 { print(top * 3) }\nprint(top * 3)", 5), ("while no() or no() and top - -1 > 0 { }\nprint(top - -1)", 5), ("for i in 0..3 { if i > 0 { break }; if i < 0 { print(xs[2]) } }\nprint(xs[2])", 5), ("if not no() or xs[5] > 0 {\nprint(xs[5])\n}", 5), ("if no() and xs[5] > 0 or xs[5] > 1 { }", 4), ("while no() and xs[5] > 0 { }\nprint(xs[5])", 5), ("for i in 0..2 { if i == 0 { continue }; print(xs[i]) }\nfor i in 0..2 {\nif i == 1 { print(xs[i + 1]) }\n}", 6), ("var c = 0\nwhile c < 2 or xs[5] > 0 {\nc += 1\nif c > 0 { continue }\nprint(xs[5])\n}", 5), ("for i in -1..len(xs) {\nprint(xs[i])\n}", 5), ("let from = 0 - 2\nfor i in reverse from..len(xs) {\nif i < 0 { print(xs[i]) }\n}", 6)] {
        let kind = if code.contains("xs[") { "index-out-of-range" } else { "result-too-big" };
        mistakes("ways", &format!("{top}{code}"), &[&format!("{kind} {line}")]);
    }
}

#[test]
fn quotient_and_remainder_of_the_same_two_numbers() {
    let low = "let low = -9223372036854775807 - 1\n";
    let both = "fn first(a: int, b: int) -> [int] { let r = a % b; let q = a / b; return [q, r] }\nfn last(a: int, b: int) -> [int] { let q = a / b; let r = a % b; return [q, r] }\nfn only(a: int, b: int) -> int { return a % b }\nfn natural(a: int, l: [int]) -> [int] { let n = len(l); return [a % n, a / n, a % n] }\n";
    for (a, b) in [(17i64, 5i64), (-17, 5), (17, -5), (-17, -5), (0, 3), (7, -1), (i64::MAX, -1), (i64::MIN, 1), (i64::MIN, 2), (i64::MAX, i64::MIN), (3, i64::MAX), (-(1 << 62), 3)] {
        let number = |n: i64| if n == i64::MIN { "low".to_string() } else { n.to_string() };
        let (q, r) = (a / b, a % b);
        prints("divide", &format!("{both}{low}let a = {}\nlet b = {}\nprint(\"{{first(a, b)}} {{last(a, b)}} {{only(a, b)}} {{natural(a, [0; 5])}}\")", number(a), number(b)), &format!("[{q}, {r}] [{q}, {r}] {r} [{}, {}, {}]", a % 5, a / 5, a % 5));
    }
    prints("divide", &format!("{both}{low}print(only(low, -1))"), "0");
    for name in ["first", "last"] {
        mistakes("divide", &format!("{both}{low}print({name}(low, -1))"), &[&format!("result-too-big {}", if name == "first" { 1 } else { 2 })]);
        mistakes("divide", &format!("{both}{low}print({name}(low, 0))"), &[&format!("divide-by-zero {}", if name == "first" { 1 } else { 2 })]);
    }
}

#[test]
fn an_index_that_is_a_sum_reports_the_first_mistake() {
    let at = |body: &str, call: &str| format!("fn loud(n: int) -> int {{ print(n); return n }}\nfn go(xs: [int], n: int, m: int, k: int) -> int {{\nvar s = 0\nvar ys = xs\n{body}\nreturn s + ys[0]\n}}\nlet top = 9223372036854775807\nlet xs = [1, 2, 3, 4, 5, 6]\nprint({call})");
    let grid = "for i in 0..n {\nfor j in 0..m {\ns += xs[i * m + j]\nys[j + i * m] = xs[i * m + j] + s\n}\n}";
    prints("sum", &at(grid, "go(xs, 2, 3, 0)"), "23");
    mistakes("sum", &at(grid, "go(xs, 3, 3, 0)"), &["index-out-of-range 7"]);
    // A product that is too big, one that is only too big with the number added, and two of them,
    // which together would be 0 again.
    let product = "for i in k..top_of(k) {\nfor j in 0..m {\ns += xs[i * n + j]\n}\n}";
    let product = |by: &str| format!("fn top_of(k: int) -> int {{ return k + 1 }}\n{}", at(product, by));
    prints("sum", &product("go(xs, 2, 2, 1)"), "8");
    mistakes("sum", &product("go(xs, top, 1, 3)"), &["result-too-big 8"]);
    mistakes("sum", &product("go(xs, 4611686018427387904, 1, 2)"), &["result-too-big 8"]);
    mistakes("sum", &product("go(xs, top, 1, 1)"), &["index-out-of-range 8"]);
    prints("sum", &product("go(xs, top, 2, 0)"), "4");
    // These would come back around to an index that is in the list.
    mistakes("sum", &product("go(xs, 4611686018427387904, 1, 4)"), &["result-too-big 8"]);
    mistakes("sum", &at("for i in 2..3 {\nfor u in 0..2 {\ns += xs[i * n + k]\n}\n}", "go(xs, top, 0, 2 - top)"), &["result-too-big 7"]);
    mistakes("sum", &at("for i in 2..3 {\nfor j in 2..3 {\nfor u in 0..2 {\ns += xs[i * n + j * m]\n}\n}\n}", "go(xs, 4611686018427387904, 4611686018427387904, 0)"), &["result-too-big 8"]);
    mistakes("sum", &at("s += xs[(n - 1) + k]", "go(xs, 1 - top, 0, 3 - top)"), &["result-too-big 5"]);
    mistakes("sum", &at("for i in n..n + 1 {\ns += xs[i + k]\n}", "go(xs, -top, 0, 3 - top)"), &["result-too-big 6"]);
    // One part, or the whole sum, may be below 0.
    prints("sum", &at("for i in 0..2 { for j in 3..5 { s += xs[i * k + j] } }", "go(xs, 0, 0, -3)"), "13");
    for (n, back, kind) in [("0", "1", "index-out-of-range 5"), ("-top", "3", "result-too-big 5"), ("-top", "top", "result-too-big 5"), ("0", "top", "index-out-of-range 5"), ("-2", "top", "result-too-big 5")] {
        let back = back.replace("top", "9223372036854775807");
        mistakes("sum", &at(&format!("s += xs[n - {back}]"), &format!("go(xs, {n}, 0, 0)")), &[kind]);
    }
    mistakes("sum", &at("for i in 0..1 {\nys[n + 1] = loud(i)\n}", "go(xs, -5, 0, 0)"), &["index-out-of-range 6"]);
    // Only a sum that is too big stops the program before it calculates the value.
    let write = "for i in 1..2 {\nfor j in 1..2 {\nys[i * n + j] = loud(7)\n}\n}";
    prints("sum", &at(write, "go(xs, 2, 0, 0)"), "7\n1");
    for (n, said, kind) in [("9", "7\n", "index-out-of-range"), ("top", "", "result-too-big")] {
        let o = run("sum", &at(write, &format!("go(xs, {n}, 0, 0)")));
        assert_eq!((o.out.as_str(), o.err.contains(kind)), (said, true), "{}", o.err);
    }
}

#[test]
fn a_list_made_from_the_one_it_replaces() {
    let row = "struct Row { n: int, xs: [int] }\n";
    prints("again", &format!("{row}var v = [3, 4]\nv = [len([v, [1]]), Row(n: 3, xs: v).n]\nprint(v)"), "[2, 3]");
    prints("again", &format!("{row}var v = [3, 4]\nv = [9, Row(n: 3, xs: v).n]\nlet other = [7, 7]\nprint(\"{{v}} {{other}}\")"), "[9, 3] [7, 7]");
    prints("again", "var v = [1, 2, 3]\nfor i in 0..3 {\nv = [i, len([v, [i, i, i]])]\nlet other = [7, 7, 7]\nprint(\"{v} {other}\")\n}", "[0, 2] [7, 7, 7]\n[1, 2] [7, 7, 7]\n[2, 2] [7, 7, 7]");
    prints("again", "var v = [true, false]\nv = [v[1]; len([v])]\nprint(v)", "[false]");
}

#[test]
fn a_list_with_a_new_name_is_not_copied() {
    let node = "struct Node { n: int, next: [Node] }\nvar list: [Node] = []\n";
    let box_ = "struct Box { n: int, next: [Box] }\nvar box = Box(n: 0, next: [])\n";
    let start = std::time::Instant::now();
    prints("renamed", &format!("{node}for i in 0..16_000 {{\nlet old = list\nlist = [Node(n: i, next: old)]\n}}\nprint(list[0].n)"), "15999");
    prints("renamed", &format!("{node}for i in 0..16_000 {{\nlet old = if i % 2 == 0 {{ list }} else {{ list }}\nlist = [Node(n: i, next: old)]\n}}\nprint(list[0].n)"), "15999");
    prints("renamed", &format!("{box_}for i in 0..16_000 {{\nlet old = box.next\nbox = Box(n: i, next: [Box(n: i, next: old)])\n}}\nprint(box.next[0].n)"), "15999");
    // Looking through two names copies nothing either, whether the list is needed later or not.
    prints("renamed", "let xs = [[1, 2]; 50_000]\nvar sum = 0\nfor i in 0..5_000 {\nlet a = xs\nlet b = a\nsum += len(b[i])\n}\nprint(sum)", "10000");
    prints("renamed", "let xs = [[1, 2]; 50_000]\nvar sum = 0\nfor i in 0..5_000 {\nlet own = [[i]]\nlet view = if i == 0 { own } else { xs }\nsum += len(view[0])\n}\nprint(sum)", "9999");
    let seconds = start.elapsed().as_secs_f64();
    assert!(seconds < 5.0, "{seconds:.1} s");
}

#[test]
fn a_list_with_a_new_name_keeps_its_value() {
    prints("new-name", r#"
fn back(xs: [int]) -> [int] { let a = xs; return a }
fn both(c: bool) -> [[int]] { let a = [1, 2]; let b = [3, 4]; let d = if c { a } else { b }; return [d, a] }
fn early(c: bool) -> [int] { let xs = [1, 2, 3]; let a = xs; if c { return a }; return [len(a)] }
fn change(var xs: [int]) -> [int] { let old = xs; xs = [0, 0]; return old }
fn risky(c: bool) -> [int] or error { let xs = [7, 7]; let a = xs; if c { return error("no") }; return a }
var xs = [5, 6]
print("{back(xs)} {both(true)} {both(false)} {early(true)} {early(false)} {risky(false) else []} {risky(true) else []}")
print(change(var xs))
print(xs)
var names = ["the first long name", "the second long name"]
var seen: [[text]] = []
for i in 0..2 {
  let was = names
  names = [was[1], "long name number {i}"]
  push(seen, was)
}
print("{seen} {names}")
for row in [[1], [2]] {
  let same = row
  print([same, same])
}
"#, r#"[5, 6] [[1, 2], [1, 2]] [[3, 4], [1, 2]] [1, 2, 3] [3] [7, 7] []
[5, 6]
[0, 0]
[["the first long name", "the second long name"], ["the second long name", "long name number 0"]] ["long name number 0", "long name number 1"]
[[1], [1]]
[[2], [2]]"#);
}
