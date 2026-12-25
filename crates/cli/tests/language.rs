//! Runs real programs through the real `tuktuk` command.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Output {
    out: String,
    err: String,
    code: i32,
}

fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tuktuk-test-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn finish(mut cmd: Command) -> Output {
    let o = cmd.output().unwrap();
    Output {
        out: String::from_utf8(o.stdout).unwrap(),
        err: String::from_utf8(o.stderr).unwrap(),
        code: o.status.code().unwrap(),
    }
}

fn tuktuk(command: &str, source: &str) -> Output {
    let dir = temp_dir();
    let file = dir.join("app.tuk");
    std::fs::write(&file, source).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tuktuk"));
    cmd.arg(command).arg(&file);
    let o = finish(cmd);
    std::fs::remove_dir_all(dir).unwrap();
    o
}

#[track_caller]
fn prints(source: &str, expected: &str) {
    let o = tuktuk("run", source);
    assert_eq!((o.err.as_str(), o.code), ("", 0), "program failed");
    assert_eq!(o.out.trim_end(), expected);
}

/// The program stops with an error that contains every one of `parts`.
#[track_caller]
fn fails(source: &str, parts: &[&str]) {
    let o = tuktuk("run", source);
    assert_eq!(o.code, 1, "expected a clean error, got code {} and:\n{}", o.code, o.err);
    for part in parts {
        assert!(o.err.contains(part), "missing {part:?} in:\n{}", o.err);
    }
}

// ---- values and operators

#[test]
fn arithmetic_follows_precedence() {
    prints("print(2 + 3 * 4 - 10 / 3)\nprint((2 + 3) * 4)\nprint(-7 / 2)\nprint(-7 % 3)\nprint(1_000_000)", "11\n20\n-3\n-1\n1000000");
}

#[test]
fn floats_print_with_a_decimal_point() {
    prints("print(1.5 + 2.5)\nprint(sqrt(2.0))\nprint(float(3) / 2.0)\nprint(int(3.9))", "4.0\n1.4142135623730951\n1.5\n3");
}

#[test]
fn whole_number_literals_fit_into_floats() {
    prints("let r = 2.5\nprint(2 * r)\nlet x: float = 3\nprint(x)\nprint(-1 + r)", "5.0\n3.0\n1.5");
}

#[test]
fn comparisons_and_logic() {
    prints("print(1 < 2 and 2 <= 2)\nprint(not (1 == 1) or 3 != 3)\nprint(1.5 > 1.0)", "true\nfalse\ntrue");
}

#[test]
fn float_arithmetic_and_comparisons() {
    prints("let a = 1.5\nlet b = 2.5\nprint(a - b)\nprint(-a)\nprint(a * b)\nvar c = a\nc -= 1\nprint(c)", "-1.0\n-1.5\n3.75\n0.5");
    let all = "print(\"{x < y} {x <= y} {x > y} {x >= y} {x == y} {x != y}\")";
    for (x, y, expected) in [
        ("1.5", "2.5", "true true false false false true"),
        ("2.5", "1.5", "false false true true false true"),
        ("1.5", "1.5", "false true false true true false"),
        ("0.0 / 0.0", "1.5", "false false false false false true"),
    ] {
        prints(&format!("let x = {x}\nlet y = {y}\n{all}"), expected);
    }
    prints("print(true == true)\nprint(true != true)\nprint(true == false)", "true\nfalse\nfalse");
}

#[test]
fn the_clock_moves_forward() {
    prints("let a = clock()\nwhile clock() < a + 0.02 { }\nlet b = clock()\nprint(a >= 0.0 and a < 1.0)\nprint(b - a >= 0.02 and b < 30.0)", "true\ntrue");
}

#[test]
fn and_or_skip_the_right_side_when_decided() {
    prints("fn loud() -> bool { print(\"called\"); return true }\nprint(false and loud())\nprint(true or loud())\nprint(true and loud())", "false\ntrue\ncalled\ntrue");
}

#[test]
fn text_joins_compares_and_counts_characters() {
    prints("let a = \"sa\" + \"wat\"\nprint(a)\nprint(a == \"sawat\")\nprint(a != \"sawat\")\nprint(len(\"กขค\"))", "sawat\ntrue\nfalse\n3");
}

#[test]
fn text_interpolates_any_value() {
    prints("let name = \"ตุ๊กตุ๊ก\"\nlet n = 3\nprint(\"{name} x{n + 1} {1.5} {n > 2} {[1, 2]}\")\nprint(\"\\{n\\} \\\"q\\\" a\\tb\")", "ตุ๊กตุ๊ก x4 1.5 true [1, 2]\n{n} \"q\" a\tb");
}

#[test]
fn names_can_be_thai() {
    prints("let ราคา = 50\nlet จำนวน = 3\nprint(ราคา * จำนวน)", "150");
}

// ---- variables and control flow

#[test]
fn variables_change_and_scopes_shadow() {
    prints("var x = 1\nx += 4\nx *= 3\nx -= 1\nx /= 2\nif true {\n  let x = 99\n  print(x)\n}\nprint(x)", "99\n7");
}

#[test]
fn a_const_is_its_value_everywhere() {
    prints("print(wrap(7))\nconst mod = 5\nconst low = -3\nconst name: text = \"ตุ๊ก \\{\\}\"\nconst on = true\nfn wrap(n: int) -> int {\n  if not on { return 0 }\n  return n % mod + -low\n}\nprint(\"{name} {low} {on}\")\nfor i in 0..mod step 2 { print(i) }", "5\nตุ๊ก {} -3 true\n0\n2\n4");
    // A whole number fits a float, exactly as if it were typed there.
    prints("const n = 2\nconst rate: float = 3\nlet xs: [float] = [n, rate]\nprint(xs)\nprint(1.5 * n)\nprint(5 / n)\nprint(if n > 1 { 0.5 } else { n })", "[2.0, 3.0]\n3.0\n2\n0.5");
    fails("const big = 9007199254740993\nprint(1.5 * big)", &["mixed-types"]);
    // Errors point at the place of use.
    fails("const zero = 0\nprint(1)\nprint(5 / zero)", &["divide-by-zero", "app.tuk:3"]);
    fails("const zero = 0\nprint(1)\nfor i in 0..3 step zero { }", &["bad-step", "app.tuk:3"]);
}

#[test]
fn consts_that_are_written_wrong() {
    for value in ["1 + 1", "other", "len(\"a\")", "[1]", "\"{1}\"", "not true", "if true { 1 } else { 2 }"] {
        fails(&format!("const other = 1\nconst a = {value}\nprint(a)"), &["const-value", "app.tuk:2:11"]);
    }
    fails("const a: int = 1.5", &["type-mismatch"]);
    fails("const a = -\"x\"", &["wrong-operator"]);
    fails("const a = 1\nconst a = 2", &["already-defined", "app.tuk:2:7"]);
    fails("const a = 1\na += 2", &["cannot-change", "is a const"]);
    fails("fn f() { while true { const a = 1 } }", &["const-in-block"]);
    fails("let rate = 7\nfn f() { print(rate) }", &["outside-variable", "const rate"]);
    // No variable can take the name, whichever comes first, and its uses aren't more errors.
    for other in ["let a = \"x\"; print(a + \"y\")", "for a in 0..2 { }", "for a in [1] { }", "fn f(a: text) { print(a + \"y\") }", "if true { var a = \"x\"; a += \"y\" }"] {
        let o = tuktuk("check", &format!("{other}\nconst a = 1"));
        assert_eq!((o.code, o.err.matches("error[").count(), o.err.contains("is already a const")), (1, 1, true), "{}", o.err);
    }
}

#[test]
fn if_else_chains() {
    prints("fn size(n: int) -> text {\n  if n < 10 { return \"small\" } else if n < 100 { return \"medium\" } else { return \"large\" }\n}\nprint(size(5))\nprint(size(50))\nprint(size(500))", "small\nmedium\nlarge");
}

#[test]
fn if_gives_a_value() {
    prints("let n = 7\nlet size = if n < 5 { \"small\" } else if n < 10 { \"medium\" } else { \"big\" }\nprint(size)\nprint(1 + (if n > 5 { n * 2 } else { 0 }))", "medium\n15");
    prints("fn sign(n: int) -> int {\n  return if n < 0 {\n    -1\n  }\n  else if n == 0 { 0 } else {\n    1\n  }\n}\nprint([sign(-5), sign(0), sign(9)])", "[-1, 0, 1]");
    // Every type works, and only the chosen side runs.
    prints("fn say(n: int) -> int { print(n); return n }\nlet yes = true\nvar xs = if yes { [1, 2] } else { [0; say(9)] }\npush(xs, if not yes { say(8) } else { say(3) })\nprint(xs)\nprint(if yes { 1.5 } else { 0.5 })\nif if yes { false } else { true } { print(\"no\") }", "3\n[1, 2, 3]\n1.5");
    // A list that comes out belongs to its new place.
    prints("var kept: [[int]] = []\nfor i in 0..2 {\n  var a = [i; 2]\n  push(kept, if i == 0 { a } else { a })\n  push(a, 5)\n}\nvar a = [1]\nlet b = [2]\nvar c = if len(kept) > 1 { a } else { b }\npush(c, 3)\npush(a, 4)\nprint(\"{kept} {a} {b} {c}\")", "[[0, 0], [1, 1]] [1, 4] [2] [1, 3]");
    fails("let zero = 0\nprint(if zero == 0 {\n  1 / zero\n} else { 2 })", &["divide-by-zero", "app.tuk:3"]);
    // Only the shapes that can't overflow skip the check.
    for value in ["if x >= 0 { x - -5 } else { x }", "if x >= 0 { x + 1 } else { x }", "if x % 2 == 0 { x / 2 } else { 3 * x + 1 }"] {
        fails(&format!("let x = 9223372036854775807\nprint({value})"), &["result-too-big", "app.tuk:2"]);
    }
    // A calculation both the condition and a side use runs twice when it could do something,
    // and stops on the line it is on.
    prints("fn log(n: int) -> int { print(n); return n }\nlet xs = [5, 9]\nprint(if xs[0] + xs[1] >= 7 { xs[0] + xs[1] - 7 } else { xs[0] + xs[1] })\nprint(if log(3) >= 2 { log(3) - 2 } else { log(3) })\nprint(if xs[0] - xs[1] < 0 { xs[0] - xs[1] + 7 } else { xs[0] - xs[1] })", "7\n3\n3\n1\n3");
    // Calculations that only look alike stay apart.
    prints("let a = 5\nlet b = 9\nlet xs = [5, 9]\nlet ys = [1, 2]\nlet p = 1\nprint(if a + b >= 7 { a - b - 7 } else { a + b })\nprint(if a + b >= 7 { a + p - 7 } else { a + b })\nprint(if xs[1] >= 7 { ys[1] - 7 } else { xs[1] })\nprint(if xs[1] >= 7 { xs[0] - 7 } else { xs[1] })\nprint(if -a < 0 { -b + 7 } else { -a })", "-11\n-1\n-5\n-2\n-2");
    fails("let big = 9223372036854775807\nprint(1)\nprint(if big + 1 >= 3 { big + 1 - 3 } else { big + 1 })", &["result-too-big", "app.tuk:3"]);
}

#[test]
fn if_values_agree_on_one_type() {
    prints("let n = 5\nlet a: float = if n > 3 { 1 } else { 2 }\nprint(a)\nprint(if n > 9 { 2.5 } else if n > 3 { 1 } else { 2 })\nprint(0.5 * (if n > 3 { 3 } else { 4 }))\nlet none: [int] = if n > 3 { [] } else { [1] }\nprint(none)", "1.0\n1.0\n1.5\n[]");
    fails("let n = 5\nlet a: float = if n > 3 { 1 } else { n }", &["type-mismatch", "app.tuk:2:38", "float(...)"]);
    fails("let n = 5\nlet a = if n > 3 { 1 } else { \"x\" }", &["type-mismatch", "app.tuk:2:31"]);
    fails("let n = 5\nprint(0.5 * (if n > 3 { 1 } else { n }))", &["mixed-types"]);
}

#[test]
fn if_values_that_are_written_wrong() {
    fails("let a = 1 + if true { 1 } else { 2 }", &["syntax", "put the whole `if` in parentheses"]);
    fails("let a = if true { 1 }\nprint(a)", &["missing-else", "app.tuk:1:9"]);
    fails("let a = if true { let b = 1; b } else { 2 }", &["syntax", "expected a value"]);
    fails("let a = if true { 1; 2 } else { 2 }", &["syntax", "holds just that value"]);
    fails("var b = 1\nlet a = if b = 1 { 1 } else { 2 }", &["assign-in-condition"]);
    fails("let a = true ? 1 : 2", &["unknown-symbol", "if a { b } else { c }"]);
    let deep = format!("let a = {}1{}", "if true { 1 } else ".repeat(5000) + "{ ", " }");
    assert_eq!(tuktuk("check", &deep).code, 1);
}

#[test]
fn loops_break_and_continue() {
    prints("var total = 0\nfor i in 0..10 {\n  if i == 3 { continue }\n  if i == 6 { break }\n  total += i\n}\nprint(total)\nvar n = 0\nwhile true {\n  n += 1\n  if n < 5 { continue }\n  break\n}\nprint(n)\nfor i in 5..5 { print(\"never\") }", "12\n5");
}

#[test]
fn ranges_go_backwards_and_in_steps() {
    prints("for i in reverse 0..3 { print(i) }\nfor i in 0..5 step 2 { print(i) }\nfor i in reverse 0..6 step 2 { print(i) }", "2\n1\n0\n0\n2\n4\n4\n2\n0");
    // `step` is still an ordinary name, and `continue` still moves on.
    prints("let step = 2\nlet n = 7\nfor i in reverse 1..n step step {\n  if i == 3 { continue }\n  print(i)\n}", "5\n1");
    // Each part runs once, from left to right.
    prints("fn say(n: int) -> int { print(n); return n }\nfor i in reverse say(0)..say(4) step say(3) { print(\"i {i}\") }", "0\n4\n3\ni 3\ni 0");
    fails("let s = 0\nfor i in 5..0 step s { print(i) }", &["bad-step", "steps of 0", "app.tuk:2"]);
    fails("for i in 0..3 step 1.5 { print(i) }", &["type-mismatch"]);
    fails("for x in reverse [1, 2] { print(x) }", &["syntax", "`reverse` needs a range"]);
}

#[test]
fn every_range_matches_rust_up_to_the_ends_of_int() {
    let (low, high) = (i64::MIN, i64::MAX);
    let mut ranges: Vec<(i64, i64)> = (-2..7).flat_map(|to| [(-2, to), (0, to)]).collect();
    ranges.extend([(low, low), (low, low + 1), (low, low + 5), (high - 5, high), (high - 1, high), (high, low), (low, high)]);
    let (mut source, mut expected) = (String::new(), String::new());
    for (from, to) in ranges {
        for step in [1, 2, 3, 5, high / 2, high - 1, high] {
            // The whole of int in small steps would never finish.
            if i128::from(to) - i128::from(from) > i128::from(step) * 10 {
                continue;
            }
            let numbers: Vec<i128> = (i128::from(from)..i128::from(to)).step_by(step as usize).collect();
            let name = |n: i64| if n == low { "(-9223372036854775807 - 1)".to_string() } else { n.to_string() };
            // Once as literals, and once as values the compiler can't see.
            for (a, b, s) in [(name(from), name(to), name(step)), ("v[0]".into(), "v[1]".into(), "v[2]".into())] {
                source += &format!("v[0] = {}; v[1] = {}; v[2] = {step}\n", name(from), name(to));
                source += &format!("for i in {a}..{b} step {s} {{ print(i) }}\nfor i in reverse {a}..{b} step {s} {{ print(i) }}\n");
                numbers.iter().chain(numbers.iter().rev()).for_each(|n| expected += &format!("{n}\n"));
                if step == 1 {
                    source += &format!("for i in reverse {a}..{b} {{ print(i) }}\n");
                    numbers.iter().rev().for_each(|n| expected += &format!("{n}\n"));
                }
            }
        }
    }
    prints(&format!("var v = [0, 0, 0]\n{source}"), expected.trim_end());
}

#[test]
fn recursion_and_calls_before_definition() {
    prints("print(fib(20))\nprint(even(10))\nfn fib(n: int) -> int {\n  if n < 2 { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfn even(n: int) -> bool { if n == 0 { return true }; return odd(n - 1) }\nfn odd(n: int) -> bool { if n == 0 { return false }; return even(n - 1) }", "6765\ntrue");
}

#[test]
fn functions_take_every_type() {
    prints("fn show(a: int, b: float, c: bool, d: text, e: [int]) {\n  print(\"{a} {b} {c} {d} {e}\")\n}\nshow(1, 2, true, \"x\", [3])", "1 2.0 true x [3]");
}

// ---- lists

#[test]
fn lists_grow_index_and_iterate() {
    prints("var xs = [10, 20]\npush(xs, 30)\nxs[0] = 11\nxs[1] += 5\nprint(xs)\nprint(len(xs))\nvar sum = 0\nfor x in xs {\n  if x == 25 { continue }\n  sum += x\n}\nprint(sum)", "[11, 25, 30]\n3\n41");
}

#[test]
fn pop_takes_the_last_item_of_every_type() {
    prints("var a = [1, 2]\nvar f = [0.5, 1.5]\nvar b = [true, false, true]\nvar t = [\"x\", \"longer than seven\"]\nvar g = [[1], [2, 3]]\nprint(\"{pop(a)} {pop(f)} {pop(b)} {pop(t)} {pop(g)}\")\nprint(\"{a} {f} {b} {t} {g}\")\npop(a)\npush(a, 7)\npush(b, true)\nprint(\"{a} {b}\")", "2 1.5 true longer than seven [2, 3]\n[1] [0.5] [true, false] [\"x\"] [[1]]\n[7] [true, false, true]");
    // Each part runs from left to right, and the value comes before the place it goes to.
    prints("var a = [1, 5]\nvar b = [3, 9]\nprint(pop(a) - pop(b))\na[0] = pop(b)\nprint(a)", "-4\n[3]");
    fails("var a = [0, 1]\nlet b = [5]\nprint(b[pop(a)])", &["index 1", "1 item", "app.tuk:3"]);
    fails("let z = 0\nvar b = [5]\nb[7] = 1 / z", &["divide-by-zero", "app.tuk:3"]);
    fails("var a: [int] = []\nprint(1)\npop(a)", &["pop-empty", "app.tuk:3"]);
}

#[test]
fn a_list_is_a_value_of_its_own() {
    // Every way to store a list gives one that others can't reach.
    prints("var a = [1, 2]\nvar b = a\npush(b, 3)\nvar c = [a, b, a]\nc[0][0] = 9\na[1] = 7\nvar d = c\npush(d[2], 5)\nc[1] = a\na = b\na[0] = 100\nprint(\"{a} {b} {c} {d}\")", "[100, 2, 3] [1, 2, 3] [[9, 2], [1, 7], [1, 2]] [[9, 2], [1, 2, 3], [1, 2, 5]]");
    prints("struct B { items: [int], more: [[bool]], n: int }\nvar a = B(items: [1], more: [[true]], n: 1)\nvar b = a\npush(b.items, 2)\nb.more[0][0] = false\nvar all = [a, b]\npush(all[0].items, 3)\nlet old = all[1]\nall[1].items = a.items\npush(all[1].more, [])\na.items[0] = 50\nprint(a); print(b); print(all); print(old)",
        "B(items: [50], more: [[true]], n: 1)\nB(items: [1, 2], more: [[false]], n: 1)\n[B(items: [1, 3], more: [[true]], n: 1), B(items: [1], more: [[false], []], n: 1)]\nB(items: [1, 2], more: [[false]], n: 1)");
    // A list that is empty again still has room, which its copy can't use.
    prints("var a = [1, 2]\npop(a); pop(a)\nvar b = a\nvar g = [a, b]\npush(a, 3); push(b, 4); push(g[0], 5); push(g[1], 6)\nprint(\"{a} {b} {g}\")", "[3] [4] [[5], [6]]");
    // Each item of `[value; count]` is its own, at every depth.
    prints("struct R { to: [int] }\nvar g = [[[0; 2]; 2]; 2]\ng[0][1][0] = 5\nvar r = [R(to: [1]); 3]\npush(r[1].to, 2)\nlet none = [[1]; 0]\nprint(\"{g} {r} {none}\")", "[[[0, 0], [5, 0]], [[0, 0], [0, 0]]] [R(to: [1]), R(to: [1, 2]), R(to: [1])] []");
    // A function can't reach back into its caller, and a caller not into a function's result.
    prints("fn keep(a: [int]) -> [int] { return a }\nfn both(a: [[int]], i: int) -> [int] { var row = a[i]; push(row, 0); return row }\nvar x = [1]\nvar y = keep(x)\npush(y, 2)\nlet g = [x, y]\nvar z = both(g, 1)\nz[0] = 8\nprint(\"{x} {y} {g} {z}\")", "[1] [1, 2] [[1], [1, 2]] [8, 2, 0]");
}

#[test]
fn a_name_for_part_of_a_list_keeps_what_it_saw() {
    // The compiler may look straight into the other list, but only while that can't be noticed.
    for (change, expected) in [
        ("", "[2, 3] [[1], [2, 3]]"),
        ("push(g[1], 4)", "[2, 3] [[1], [2, 3, 4]]"),
        ("g[1] = [7]", "[2, 3] [[1], [7]]"),
        ("g = [[0]]", "[2, 3] [[0]]"),
        ("swap(g, 0, 1)", "[2, 3] [[2, 3], [1]]"),
        ("pop(g)", "[2, 3] [[1]]"),
        ("grow(var g)", "[2, 3] [[1], [2, 3, 9], []]"),
        ("grow(var g[1])", "[2, 3] [[1], [2, 3, 9]]"),
        ("if len(g) > 1 { g[1][0] = 6 }", "[2, 3] [[1], [6, 3]]"),
        ("for i in 0..2 { g[1][i] = row[1 - i] }", "[2, 3] [[1], [3, 2]]"),
    ] {
        let grow = if change == "grow(var g)" { "fn grow(var g: [[int]]) { push(g[1], 9); push(g, []) }" } else { "fn grow(var r: [int]) { push(r, 9) }" };
        prints(&format!("{grow}\nvar g = [[1], [2, 3]]\nlet row = g[1]\n{change}\nprint(\"{{row}} {{g}}\")"), expected);
        // The same through a second name, in a loop and in a struct.
        prints(&format!("{grow}\nvar g = [[1], [2, 3]]\nlet first = g\nlet row = first[1]\nfor k in 0..1 {{ {change} }}\nprint(\"{{row}} {{g}}\")"), expected);
    }
    // A name that is needed again in the next round.
    prints("var a = [1]\nvar last = a\nfor i in 0..3 {\n  let before = last\n  push(last, i)\n  a = last\n  print(\"{before} {a}\")\n}\nprint(a)", "[1] [1, 0]\n[1, 0] [1, 0, 1]\n[1, 0, 1] [1, 0, 1, 2]\n[1, 0, 1, 2]");
    prints("var a = [1]\nvar b = [2]\nvar n = 0\nwhile n < 3 {\n  n += 1\n  let old = a\n  a = b\n  a[0] += 10\n  if n == 2 { continue }\n  b = old\n  if n == 3 { break }\n}\nprint(\"{a} {b}\")", "[11] [11]");
}

#[test]
fn a_long_text_is_shared_without_anyone_noticing() {
    // Texts up to 7 bytes are kept in another way, so each case goes past that size, or across it.
    let start = "fn twice(t: text) -> text { return t + t }\nfn same(t: text) -> text { return t }\nfn add(var t: text, more: text) -> text { let old = t; t += more; t = t + \"!\"; return old }\n";
    for word in ["", "a", "1234567", "12345678", "ที่", "ตุ๊กตุ๊กคันที่หนึ่ง"] {
        let w = word;
        let program = format!(r#"{start}var s = "{w}"
var t = s
t += "-"
s = s + s
s += s
let u = s
s += t + t
var l = [s, t, u, t, "{w}"]
l[1] += "?"
l[4] = l[1] + l[4]
l[3] += l[3]
push(l, l[0])
var all = ""
for x in l {{ all += x; if len(all) > 400 {{ break }} }}
print(s); print(t); print(u); print(l); print(all)
let more = s + u
print(add(var s, more)); print(add(var l[2], "{w}")); print(s); print(l[2])
let v = if len(s) > 3 {{ same(s) }} else {{ "other" }}
s = twice(same(v)) + pop(l)
print(v); print(s); print(len(twice(u))); print(twice(v) == s); print("{{v}}" == v)"#);
        let tt = format!("{w}-");
        let s1 = w.repeat(4);
        let s2 = format!("{s1}{tt}{tt}");
        let l1 = format!("{tt}?");
        let mut l = vec![s2.clone(), l1.clone(), s1.clone(), tt.repeat(2), format!("{l1}{w}"), s2.clone()];
        let show = |l: &[String]| format!("[{}]", l.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(", "));
        let mut all = String::new();
        for x in &l {
            all += x;
            if all.chars().count() > 400 { break }
        }
        let s3 = format!("{s2}{s2}{s1}!");
        let l2 = format!("{s1}{w}!");
        let mut expected = format!("{s2}\n{tt}\n{s1}\n{}\n{all}\n{s2}\n{s1}\n{s3}\n{l2}\n", show(&l));
        let last = l.pop().unwrap();
        let s4 = format!("{s3}{s3}{last}");
        expected += &format!("{s3}\n{s4}\n{}\n{}\ntrue", s1.chars().count() * 2, last.is_empty());
        prints(&program, &expected);
    }
    // One side is held while the other uses it for the last time, and `str` of a text is the text.
    prints("fn all(l: [text]) -> text { var s = \"\"; for t in l { s += t }; return s }\nfn f() -> bool { let t = \"nine bytes\" + str(2); return t == all([t]) }\nfn g() -> text { let t = \"nine bytes\" + str(1); let u = str(t); return str(u) + str(all([u]) == t) }\nprint(\"{f()} {g()} {str(g()) != g()}\")", "true nine bytes1true false");
    // In a struct, and built up over a loop that keeps some of it on the way.
    prints("struct P { name: text, tags: [text], n: int }\nvar p = P(name: \"somewhere far\", tags: [\"a long tag here\"], n: 1)\nvar q = p\nq.name += \" away\"\np.tags[0] += \" too\"\npush(q.tags, p.name + q.name)\nlet ps = [p, q, p]\nprint(\"{ps}\")\nvar steps: [text] = []\nvar line = \"\"\nfor i in 0..12 { line += \"{i},\"; if i % 5 == 4 { push(steps, line) }; if i == 10 { line = \"new \" } }\nprint(\"{steps} {line}\")\nprint([\"a longer text\"; 2])\nlet none = [\"a longer text\"; 0]\nprint(len(none))",
        "[P(name: \"somewhere far\", tags: [\"a long tag here too\"], n: 1), P(name: \"somewhere far away\", tags: [\"a long tag here\", \"somewhere farsomewhere far away\"], n: 1), P(name: \"somewhere far\", tags: [\"a long tag here too\"], n: 1)]\n[\"0,1,2,3,4,\", \"0,1,2,3,4,5,6,7,8,9,\"] new 11,\n[\"a longer text\", \"a longer text\"]\n0");
}

#[test]
fn a_list_stays_while_anything_still_needs_it() {
    let start = "struct B { items: [int], n: int }\nfn total(g: [[int]]) -> int { var t = 0; for r in g { for x in r { t += x } }; return t }\nfn both(l: [int], n: int) -> int { return len(l) * 100 + n }\nfn make(n: int) -> [int] { return [n; n] }\nfn grid() -> [[int]] { return [[1, 2], [3]] }\nfn boxed(n: int) -> B { return B(items: make(n), n: n) }\n";
    let program = |body: &str, expected: &str| prints(&format!("{start}{body}"), expected);
    // One part of a statement is held while a later part uses the list for the last time.
    program("fn f() -> int { let a = [1, 2, 3]; return both(a, total([a])) }\nprint(f())", "306");
    program("fn f() -> int { let a = [1, 2, 0]; return a[total([a]) - 1] }\nprint(f())", "0");
    program("fn f() { var a = [1, 2]; a[1] = total([a]); var g = [[5], a]; g[0][0] = total(g) }\nfn h() { var a = [1, 2]; a[1] = total([a]) }\nf()\nh()\nprint(total([[1], [2]]))", "3");
    program("fn f() -> [[int]] { let a = [1]; return [a, [total([a, a])], a] }\nprint(f())", "[[1], [2], [1]]");
    program("fn f() -> int { let g = [[1, 2], [3]]; return total([g[0]; total([g[1]]) - 1]) }\nprint(f())", "6");
    // A list that went somewhere in one round or on one path is there in the next, and on the other.
    program("let a = [1, 2]\nvar out: [[int]] = []\nfor i in 0..4 {\n  if i == 1 { push(out, a); continue }\n  if i == 3 { push(out, a); break }\n  print(len(a))\n}\nprint(out)", "2\n2\n[[1, 2], [1, 2]]");
    program("fn f(c: bool) -> [[int]] {\n  let a = [1]\n  var out: [[int]] = []\n  push(out, a)\n  let b = if c { [0] } else { a }\n  push(out, b)\n  if c { push(out, b) } else { return out }\n  return out\n}\nprint(\"{f(true)} {f(false)}\")", "[[1], [0], [0]] [[1], [1]]");
    program("fn f(n: int) -> int {\n  var kept = [n]\n  var i = 0\n  while i < n {\n    i += 1\n    let now = kept\n    if i % 2 == 0 { kept = [i, len(now)]; continue }\n    for x in now { if x == 3 { return total([now, kept]) } }\n    kept = now\n    push(kept, i)\n  }\n  return total([kept])\n}\nprint(\"{f(0)} {f(1)} {f(4)} {f(9)}\")", "0 2 7 14");
    // What a `var` parameter holds goes back, whole, also when it was the answer.
    program("fn f(var b: B) -> [int] { return b.items }\nfn g(var b: B) -> B { b.n += 1; return b }\nvar b = B(items: [1], n: 1)\nvar x = f(var b)\npush(x, 2)\nvar c = g(var b)\npush(c.items, 3)\nprint(\"{b} {x} {c}\")", "B(items: [1], n: 2) [1, 2] B(items: [1, 3], n: 2)");
    // Values that nothing keeps: an item, a field, a length and a loop, also left early.
    program("print(\"{grid()[0][1]} {grid()[0]} {boxed(3).items} {boxed(2).n} {boxed(2).items[1]} {len(make(4))} {len(grid()[0])} {[boxed(1), boxed(2)][1].items}\")\ngrid()\nboxed(2)\nvar g = grid()\npop(g)\nfn find(n: int) -> int { for r in grid() { for x in r { if x == n { return len(r) } } }; return -1 }\nfor r in grid() { for x in make(3) { if x == 3 { break } }; if len(r) == 2 { continue }; print(r) }\nprint(\"{find(2)} {find(3)} {find(9)} {g}\")", "2 [1, 2] [3, 3, 3] 2 2 4 2 [2, 2]\n[3]\n2 1 -1 [[1, 2]]");
    // A list goes after its last use. A name for part of it is a use, and so is a new value.
    program("fn f() -> int {\n  let g = grid()\n  let r = g[0]\n  let x = r\n  var s = make(2)\n  print(s)\n  var junk = [9; 4]\n  junk[0] = 8\n  s = [7, 7, 7]\n  for y in x { junk[1] = y }\n  return x[1] + junk[1]\n}\nprint(f())", "[2, 2]\n4");
    // Deeper than any stack.
    program("struct N { kids: [N] }\nfn f(n: int) -> int {\n  var at = N(kids: [])\n  for i in 0..n { at = N(kids: [at]) }\n  var other = at\n  at.kids = []\n  var left = 0\n  while len(other.kids) > 0 { let next = pop(other.kids); other = next; left += 1 }\n  return left\n}\nprint(f(300_000))", "300000");
}

#[test]
fn a_var_parameter_is_the_callers_value() {
    prints("struct P { x: int, on: bool, items: [int] }\nfn all(var i: int, var f: float, var b: bool, var t: text, var l: [int], var p: P) {\n  i += 1; f *= 2.0; b = not b; t = t + \"!\"; l = [i]; push(l, 5); p.x = i; p.on = true; push(p.items, i)\n}\nvar i = 1; var f = 1.5; var b = true; var t = \"longer than seven\"; var l = [0]; var p = P(x: 0, on: false, items: [])\nall(var i, var f, var b, var t, var l, var p)\nprint(\"{i} {f} {b} {t} {l} {p}\")\nvar is = [1, 2]; var fs = [1.5]; var bs = [true, true, true]; var ts = [\"a\"]; var ls = [[1], [2]]; var ps = [p, p]\nall(var is[1], var fs[0], var bs[1], var ts[0], var ls[0], var ps[1])\nprint(\"{is} {fs} {bs} {ts} {ls} {ps}\")\nvar qs = ps; var rs = ps\nall(var ps[0].x, var fs[0], var qs[0].on, var ts[0], var rs[0].items, var p)\nprint(\"{ps[0]} {qs[0]} {rs[0]}\")",
        "2 3.0 false longer than seven! [2, 5] P(x: 2, on: true, items: [2])\n[1, 3] [3.0] [true, false, true] [\"a!\"] [[3, 5], [2]] [P(x: 2, on: true, items: [2]), P(x: 3, on: true, items: [2, 3])]\nP(x: 3, on: true, items: [2]) P(x: 2, on: false, items: [2]) P(x: 2, on: true, items: [3, 5])");
    // Through several functions, and from every way out of one.
    prints("fn down(var n: int, var log: [int]) -> int {\n  if n == 0 { return 7 }\n  n -= 1\n  push(log, n)\n  let r = down(var n, var log)\n  n += 10\n  return r\n}\nfn early(var n: int) { n = 1; if n == 1 { return }; n = 2 }\nfn late(var n: int) { n = 3 }\nvar n = 3\nvar log: [int] = []\nlet r = down(var n, var log)\nprint(\"{r} {n} {log}\")\nearly(var n); print(n)\nlate(var n); print(n)", "7 30 [2, 1, 0]\n1\n3");
    // However a list grows or is replaced, also far down, the caller's name follows it.
    prints("fn a(var l: [int], n: int) { b(var l, n) }\nfn b(var l: [int], n: int) { c(var l, n) }\nfn c(var l: [int], n: int) { for i in 0..n { push(l, i) } }\nfn reset(var l: [int]) { l = [7, 8, 9, 10, 11, 12, 13, 14, 15, 16] }\nfn first(var g: [[int]]) { reset(var g[0]) }\nstruct B { l: [int], n: int }\nfn inside(var b: B) { a(var b.l, 40); b.n = len(b.l) }\nvar x = [1]\na(var x, 50)\nprint(\"{len(x)} {x[50]}\")\nreset(var x)\nprint(x)\nvar g = [[1], [2]]\nfirst(var g)\na(var g[1], 60)\nprint(\"{len(g[0])} {g[0][9]} {len(g[1])} {g[1][60]}\")\nvar b = B(l: [], n: 0)\ninside(var b)\ninside(var b)\nprint(\"{b.n} {b.l[79]}\")", "51 49\n[7, 8, 9, 10, 11, 12, 13, 14, 15, 16]\n10 16 61 59\n80 39");
    // A parameter without `var` stays what it was, and a copy of it can change.
    prints("fn f(l: [int]) -> int { var m = l; push(m, 1); return len(m) + len(l) }\nlet a = [1]\nprint(f(a) + len(a))", "4");
    fails("fn f(var xs: [int]) { let n = xs[3] }\nvar a = [1]\nf(var a)", &["index 3", "app.tuk:1"]);
    fails("fn f(var n: int) { n = 1 }\nvar a = [1]\nf(var a[1])", &["index 1", "app.tuk:3"]);
}

#[test]
fn changing_what_belongs_to_someone_else() {
    for (line, parts) in [
        ("push(fixed, 1)", ["cannot-change", "var fixed"]),
        ("pop(fixed)", ["cannot-change", "var fixed"]),
        ("swap(fixed, 0, 1)", ["cannot-change", "var fixed"]),
        ("fixed[0] = 1", ["cannot-change", "var fixed"]),
        ("fixed = [1]", ["cannot-change", "var fixed"]),
        ("add(var fixed)", ["cannot-change", "var fixed"]),
        ("add(free)", ["var-argument", "write `var` before it"]),
        ("see(var free)", ["var-argument", "leave `var` out, or write `var l: [int]`"]),
        ("push(var free, 1)", ["var-argument", "leave `var` out"]),
        ("print([1, var count])", ["var-argument", "leave `var` out"]),
        ("print([var free])", ["syntax", "found `var`"]),
        ("add(var [1])", ["bad-target", "has no name"]),
        ("add(var copy(free))", ["bad-target", "store it with `var` first"]),
        ("push(copy(free), 1)", ["bad-target", "the change would be lost"]),
        ("copy(free)[0] = 1", ["bad-target", "has no name"]),
        ("half(var count)", ["type-mismatch", "needs exactly float"]),
        ("add(free, 1)", ["wrong-argument-count", "fn add(var l: [int])"]),
        ("for x in [[1]] { push(x, 1) }", ["cannot-change", "var other = x"]),
        ("add(var free", ["syntax", "expected `)`"]),
    ] {
        fails(&format!("fn add(var l: [int]) {{ push(l, 1) }}\nfn see(l: [int]) {{ }}\nfn copy(l: [int]) -> [int] {{ return l }}\nfn half(var f: float) {{ }}\nlet fixed = [1, 2]\nvar free = [1]\nvar count = 1\n{line}"), &parts);
    }
    fails("fn f(l: [int]) { push(l, 1) }", &["cannot-change", "write `var l` in the parameters", "var other = l"]);
    fails("const n = 1\nfn f(var a: int) { }\nf(var n)", &["cannot-change", "is a const"]);
}

#[test]
fn a_list_cannot_change_while_a_loop_goes_through_it() {
    for change in ["pop(xs)", "push(xs, 1)", "xs[0] = 1", "xs = [1]", "swap(xs, 0, 1)", "eat(var xs)", "for y in [1] { pop(xs) }", "if x == 1 { xs[0] += 1 }"] {
        fails(&format!("fn eat(var l: [int]) {{ pop(l) }}\nvar xs = [1, 2]\nfor x in xs {{ {change} }}"), &["changed-in-loop", "app.tuk:3"]);
    }
    // Going through one part keeps the whole still.
    fails("var g = [[1], [2]]\nfor x in g[0] { g[1] = [x] }", &["changed-in-loop", "`g`"]);
    fails("struct B { items: [int], n: int }\nvar b = B(items: [1], n: 0)\nfor x in b.items { b.n += x }", &["changed-in-loop"]);
    fails("var a = [1]\nvar b = [2]\nfor x in (if len(a) > 0 { a } else { b }) { push(b, x) }", &["changed-in-loop", "`b`"]);
    // Afterwards, in an inner loop over another list, and through the indexes it can change.
    prints("var xs = [1, 2]\nfor x in xs { var ys = [x]; for y in [x] { push(ys, y) }; print(ys) }\npush(xs, 3)\nfor i in 0..len(xs) { push(xs, xs[i] * 10) }\nlet old = xs\nfor x in old { if x > 9 { pop(xs) } }\nprint(xs)", "[1, 1]\n[2, 2]\n[1, 2, 3]");
    // A list that only the loop knows, and one that shrinks between two loops.
    prints("fn make(n: int) -> [int] { return [n; n] }\nfor x in make(3) { print(x) }\nvar xs = [1, 2, 3]\nwhile len(xs) > 0 { for x in xs { print(x) }; pop(xs) }", "3\n3\n3\n1\n2\n3\n1\n2\n1");
}

#[test]
fn swap_exchanges_two_items() {
    prints("var a = [1, 2, 3]\nswap(a, 0, 2)\nswap(a, 1, 1)\nvar b = [true, false]\nswap(b, 0, 1)\nvar g = [[1], [2, 3]]\nswap(g, 1, 0)\nvar t = [\"x\", \"longer than seven\"]\nswap(t, 0, 1)\nprint(\"{a} {b} {g} {t}\")", "[3, 2, 1] [false, true] [[2, 3], [1]] [\"longer than seven\", \"x\"]");
    fails("var a = [1, 2]\nswap(a, 0, 2)", &["index 2", "app.tuk:2"]);
    fails("var a = [1, 2]\nswap(a, -1, 0)", &["index -1", "app.tuk:2"]);
    fails("var a = 1\nvar b = 2\nswap(a, b)", &["wrong-argument-count", "swap(list, index, index)"]);
    fails("swap(1, 2, 3)", &["not-a-list"]);
    fails("swap([1], 0, 0.5)", &["type-mismatch"]);
}

#[test]
fn structs_hold_named_fields_and_are_copied() {
    let road = "struct Road { to: int, cost: float, open: bool, name: text }\n";
    // Fields in any order, run in the order written. A struct passed or stored is a copy.
    prints(&format!("{road}fn log(n: int) -> int {{ print(n); return n }}\nvar a = Road(name: \"long name here\", cost: 1, to: log(2), open: log(1) == 1)\nlet b = a\na.cost += 0.5\na.to = 9\nprint(a)\nprint(b)\nprint(\"{{b.name}} {{a.cost * 2}}\")"),
        "2\n1\nRoad(to: 9, cost: 1.5, open: true, name: \"long name here\")\nRoad(to: 2, cost: 1.0, open: true, name: \"long name here\")\nlong name here 3.0");
    // A function can take and give back structs, also recursively, and a type can be used above its struct.
    prints("fn far(v: V, n: int) -> V {\n  if n == 0 { return v }\n  return far(V(x: v.x + 1, y: v.y, z: v.z * 2), n - 1)\n}\nstruct V { x: int, y: int, z: int }\nfn change(v: V) -> int { var w = v; w.x = 100; return w.x }\nlet v = V(x: 0, y: 5, z: 1)\nprint(far(v, 10))\nprint(change(v))\nprint(v.x)\nprint(far(v, 3).z)", "V(x: 10, y: 5, z: 1024)\n100\n0\n8");
    prints("struct P { x: int }\nlet a = P(x: 1)\nlet b = P(x: 2)\nvar p = if a.x > b.x { a } else { b }\nprint(p)\np = if true { P(x: 7) } else { a }\nprint(\"{p} {a} {b}\")", "P(x: 2)\nP(x: 7) P(x: 1) P(x: 2)");
}

#[test]
fn lists_of_structs() {
    let v = "struct V { x: int, y: int, z: int }\nstruct F { on: bool }\n";
    prints(&format!("{v}var vs: [V] = []\nfor i in 0..1000 {{ push(vs, V(x: i, y: -i, z: 2 * i)) }}\nvar sum = 0\nfor w in vs {{ sum += w.x + w.y + w.z }}\nvs[3].y += 10\nlet kept = vs[3]\nvs[3].y = 0\nswap(vs, 0, 999)\nprint(\"{{sum}} {{len(vs)}} {{kept}} {{vs[3]}}\")\nprint(pop(vs))\nprint(\"{{vs[0]}} {{len(vs)}}\")"),
        "999000 1000 V(x: 3, y: 7, z: 6) V(x: 3, y: 0, z: 6)\nV(x: 0, y: 0, z: 0)\nV(x: 999, y: -999, z: 1998) 999");
    prints(&format!("{v}var fs = [F(on: true), F(on: false)]\nfs[1].on = not fs[1].on\nvar many = [V(x: 1, y: 2, z: 3); 3]\nmany[1].x = 9\nvar rows: [[V]] = []\npush(rows, many)\nprint(\"{{fs}} {{many}} {{rows[0][1].x}}\")"),
        "[F(on: true), F(on: true)] [V(x: 1, y: 2, z: 3), V(x: 9, y: 2, z: 3), V(x: 1, y: 2, z: 3)] 9");
    prints("struct Place { name: text, near: [Place] }\nvar home = Place(name: \"home\", near: [Place(name: \"shop\", near: [])])\npush(home.near, Place(name: \"park\", near: []))\nprint(home)", "Place(name: \"home\", near: [Place(name: \"shop\", near: []), Place(name: \"park\", near: [])])");
    // One field straight from an item, and a bool kept as a whole word in memory that held -1 before.
    prints(&format!("{v}let vs = [V(x: 1, y: 2, z: 3), V(x: 4, y: 5, z: 6)]\nprint(vs[1].z - vs[0].y)\nvar junk: [int] = []\nfor i in 0..100000 {{ push(junk, -1) }}\nvar fs: [F] = []\nfor i in 0..20000 {{ push(fs, F(on: false)) }}\nprint(len(str(fs)))"), "4\n280000");
    fails(&format!("{v}var vs = [V(x: 1, y: 2, z: 3)]\nprint(1)\nvs[1].x = 5"), &["index 1", "app.tuk:5"]);
    fails(&format!("{v}let vs: [V] = []\nprint(vs[0].z)"), &["index 0", "app.tuk:4"]);
    fails(&format!("{v}var vs: [V] = []\nlet w = pop(vs)"), &["pop-empty", "app.tuk:4"]);
}

#[test]
fn structs_that_are_written_wrong() {
    let p = "struct P { x: int, y: int }\n";
    fails(&format!("{p}let a = P(x: 1, y: 2)\nprint(a.z)"), &["unknown-field", "`P` has no field `z`", "app.tuk:3:7"]);
    fails(&format!("{p}let a = P(x: 1, z: 2)"), &["unknown-field", "did you mean `x`?", "app.tuk:2:17"]);
    fails(&format!("{p}let a = P(x: 1)"), &["missing-field", "needs a value for `y`", "P(x: ..., y: ...)"]);
    fails(&format!("{p}let a = P(1, 2)"), &["missing-field", "no field name", "app.tuk:2:11"]);
    fails(&format!("{p}let a = P(x: 1, y: 2, x: 3)"), &["already-defined", "given twice"]);
    fails(&format!("{p}let a = P(x: 1, y: 2)\na.x = 3"), &["cannot-change", "var a"]);
    fails(&format!("{p}fn f(a: P) {{ a.x = 3 }}"), &["cannot-change", "var other = a", "`var a` in the parameters"]);
    fails(&format!("{p}let a = P(x: 1, y: 2)\nprint(a == a)"), &["wrong-operator", "a.cost == b.cost"]);
    fails(&format!("{p}var a = P(x: 1, y: 2)\na.x = 1.5"), &["type-mismatch"]);
    fails(&format!("{p}let xs = [P(x: 1, y: 2)]\nprint(xs.x)"), &["unknown-field", "pick an item first"]);
    fails("print(5.x)", &["unknown-field", "int has no fields"]);
    fails("let n = 5\nprint(n.x)", &["unknown-field", "int has no fields"]);
    fails("fn f(a: int) -> int { return a }\nprint(f(a: 1))", &["syntax", "`a:` only goes before"]);
    fails("struct P { x: int, x: int }", &["already-defined", "already has a field `x`"]);
    fails("struct P { x: int }\nstruct P { y: int }", &["already-defined", "app.tuk:2:8"]);
    fails("struct P { x: int }\nfn P() { }", &["already-defined"]);
    fails("struct P { x: int }\nstruct Q { p: P }", &["nested-struct", "[P]"]);
    fails("struct P { x: P }", &["nested-struct"]);
    fails("fn f() {\n  struct P { x: int }\n}", &["struct-in-block", "app.tuk:2:3"]);
    fails("struct P { }", &["syntax", "at least one field"]);
    fails("struct P { x: int y: int }", &["syntax", "between fields"]);
    fails("let a: Pointt = 1\nstruct Point { x: int }", &["unknown-type", "the structs"]);
}

#[test]
fn min_max_and_abs() {
    let low = "let low = -9223372036854775807 - 1\n";
    prints(&format!("{low}print(\"{{min(2, -3)}} {{max(2, -3)}} {{min(low, 5)}} {{max(low, 5)}} {{min(4, 4)}} {{abs(-7)}} {{abs(7)}} {{abs(0)}} {{abs(low + 1)}}\")"), "-3 2 -9223372036854775808 5 4 7 7 0 9223372036854775807");
    fails(&format!("{low}print(abs(low))"), &["result-too-big", "app.tuk:2"]);
    // A float that isn't a number stays visible, on whichever side it is.
    prints("let nan = 0.0 / 0.0\nprint(\"{min(1.5, 0.5)} {max(1, 2.5)} {abs(-0.5)} {min(nan, 1)} {min(1, nan)} {max(nan, 1)} {max(1, nan)} {abs(-0.0)}\")", "0.5 2.5 0.5 NaN NaN NaN NaN 0.0");
    fails("let n = 1\nprint(min(n, 0.5))", &["mixed-types", "float(...)"]);
    fails("print(max(\"a\", \"b\"))", &["type-mismatch", "needs int or float"]);
    fails("print(abs(true))", &["type-mismatch"]);
    fails("print(min([1, 2]))", &["wrong-argument-count", "min(a, b)"]);
    fails("fn min(a: int, b: int) -> int { return a }", &["already-defined"]);
}

#[test]
fn lists_hold_every_type() {
    prints("var b = [true, false]\nb[1] = true\nprint(b)\nprint([1.5, 2])\nprint([\"a\", \"b\"])\nvar grid = [[1, 2], [3]]\npush(grid[1], 4)\nprint(grid)\nlet empty: [int] = []\nprint(empty)\nprint([0; 3])", "[true, true]\n[1.5, 2.0]\n[\"a\", \"b\"]\n[[1, 2], [3, 4]]\n[]\n[0, 0, 0]");
}

#[test]
fn loops_go_through_lists_of_every_type() {
    prints("for x in [1.5, 2] { print(x) }\nfor b in [true, false] { print(b) }\nlet none: [text] = []\nfor t in none { print(t) }\nfor row in [[1], [2, 3]] { print(len(row)) }", "1.5\n2.0\ntrue\nfalse\n1\n2");
}

#[test]
fn a_function_without_a_value_can_return_early() {
    prints("fn show(n: int) {\n  if n < 0 { return }\n  print(n)\n}\nshow(-1)\nshow(1)", "1");
}

#[test]
fn compound_assignment_evaluates_the_index_once() {
    prints("var xs = [0, 0]\nvar calls = 0\nfn next(var c: int) -> int { c += 1; return c - 1 }\nxs[next(var calls)] += 7\nprint(xs)\nprint(calls)", "[7, 0]\n1");
}

#[test]
fn many_lists_grow_side_by_side() {
    // Lists of every kind pass through many sizes while their neighbours do the same.
    let source = r#"struct Pair { a: int, b: bool }
var ints: [[int]] = []
var bools: [[bool]] = []
var pairs: [[Pair]] = []
for i in 0..300 {
  push(ints, [])
  push(bools, [i % 2 == 0; i % 9])
  push(pairs, [])
}
for n in 0..150 {
  for i in n + 1..300 {
    push(ints[i], i * 1000 + n)
    push(bools[i], (i + n) % 3 == 0)
    push(pairs[i], Pair(a: i - n, b: n > 70))
  }
}
var wrong = 0
for i in 0..300 {
  let count = min(i, 150)
  let start = i % 9
  if len(ints[i]) != count or len(bools[i]) != count + start or len(pairs[i]) != count { wrong += 1 }
  for n in 0..start { if bools[i][n] != (i % 2 == 0) { wrong += 1 } }
  for n in 0..count {
    if ints[i][n] != i * 1000 + n or bools[i][start + n] != ((i + n) % 3 == 0) { wrong += 1 }
    if pairs[i][n].a != i - n or pairs[i][n].b != (n > 70) { wrong += 1 }
  }
}
print(wrong)
let none: [bool] = []
print(none)"#;
    prints(source, "0\n[]");
}

#[test]
fn a_statement_changes_a_value_or_uses_it() {
    let start = "fn grow(var l: [int]) -> int { push(l, 1); return 0 }\nfn both(var a: [int], var b: [int]) { }\nvar xs = [5]\nvar n = 1\n";
    for both in ["xs[0] = grow(var xs)", "xs[grow(var xs)] = 1", "xs[0] += grow(var xs)", "push(xs, grow(var xs))", "both(var xs, var xs)", "print(len(xs) + pop(xs))", "print(pop(xs) - pop(xs))", "print(\"{pop(xs)} {xs}\")", "swap(xs, 0, pop(xs))", "n = len(xs) + pop(xs)", "xs = [pop(xs)]", "if len(xs) > 0 and pop(xs) > 1 { }", "while len(xs) > pop(xs) { }", "for i in 0..len(xs) step pop(xs) { }", "for x in [grow(var xs), len(xs)] { }"] {
        fails(&format!("{start}{both}"), &["change-and-use", "`xs`", "app.tuk:5"]);
    }
    fails("fn f() -> int { var a = [1, 2]; return pop(a) + a[0] }", &["change-and-use"]);
    fails("fn f(var n: int) -> int { n += 1; return n }\nvar n = 1\nn = f(var n)", &["change-and-use"]);
    // The index that says which part changes is worked out first, and other values may change too.
    prints(&format!("{start}var g = [[1, 2], [3, 4]]\nprint(pop(g[len(g) - 1]) + pop(xs))\ngrow(var g[len(g) - 2])\npush(xs, len(xs))\npush(xs, xs[0] + 7)\nprint(\"{{g}} {{xs}}\")"), "9\n[[1, 2, 1], [3]] [0, 7]");
}

// ---- programs that stop with an error

#[test]
fn runtime_errors_name_the_problem_and_the_line() {
    fails("let a = 1\nlet b = 0\nprint(a / b)", &["divide by zero", "app.tuk:3"]);
    fails("let b = 0\nprint(5 % b)", &["divide by zero", "app.tuk:2"]);
    fails("let xs = [1, 2, 3]\nprint(xs[3])", &["index 3", "3 items", "app.tuk:2"]);
    fails("var xs = [1]\nxs[-1] = 2", &["index -1", "app.tuk:2"]);
    fails("let n = -1\nprint([0; n])", &["-1", "app.tuk:2"]);
    fails("print(int(1.0e300))", &["too big for an int", "app.tuk:1"]);
}

#[test]
fn integer_overflow_stops_instead_of_wrapping() {
    let max = "var m = 9223372036854775807\n";
    fails(&format!("{max}m += 1"), &["too big for an int", "app.tuk:2"]);
    fails(&format!("{max}m = m * 2"), &["too big for an int"]);
    fails(&format!("{max}m = -m - 2"), &["too big for an int"]);
    fails(&format!("{max}m = -m - 1\nprint(m / -1)"), &["too big for an int", "app.tuk:3"]);
    fails(&format!("{max}m = -m - 1\nprint(-m)"), &["too big for an int", "app.tuk:3"]);
    prints(&format!("{max}m = -m - 1\nlet d = -1\nprint(m % d)"), "0");
}

#[test]
fn endless_recursion_is_an_error_not_a_crash() {
    fails("fn f(n: int) -> int { return f(n + 1) + 1 }\nprint(f(0))", &["too deep", "app.tuk:1"]);
}

#[test]
fn output_before_an_error_is_kept() {
    let o = tuktuk("run", "print(\"before\")\nlet z = 0\nprint(1 / z)");
    assert_eq!((o.out.trim_end(), o.code), ("before", 1));
}

// ---- mistakes found before running

#[test]
fn mistakes_are_found_before_anything_runs() {
    let o = tuktuk("run", "print(\"started\")\nprint(nme)");
    assert_eq!((o.out.as_str(), o.code), ("", 1));
}

#[test]
fn errors_point_at_the_code_and_suggest_a_fix() {
    fails("let name = 1\nprint(nme)", &["app.tuk:2:7", "print(nme)", "^^^", "did you mean `name`"]);
    fails("pritn(1)", &["did you mean `print`"]);
    fails("let x = 1\nx = 2", &["`x`", "var x"]);
    fails("print(1 + \"a\")", &["int", "text"]);
    fails("print(2 * \"3\")", &["int", "text", "without the quotes"]);
    fails("let a = 1\nlet b = 2.0\nprint(a + b)", &["float(...)"]);
    fails("if 1 { }", &["bool"]);
    fails("let x = 1\nif x = 2 { }", &["=="]);
    fails("let x = 1\nx == 2", &["isn't used"]);
}

#[test]
fn more_type_mistakes() {
    fails("fn f(a: int) -> int { return a }\nprint(f())", &["1 argument", "0"]);
    fails("fn f() -> int { if true { return 1 } }", &["without returning"]);
    fails("fn f() { return 1 }", &["doesn't return a value"]);
    fails("fn f() -> int { return }", &["int"]);
    fails("let x = print(1)", &["doesn't return a value"]);
    fails("let xs = []", &["[int]"]);
    fails("let xs = [1, \"a\"]", &["int", "text"]);
    fails("break", &["loop"]);
    fails("let a = 1\nlet a = 2", &["already"]);
    fails("fn print() { }", &["already"]);
    fails("fn f(a: int, a: int) { }", &["already"]);
    fails("let x: number = 1", &["number", "int"]);
    fails("let xs = [1]\nprint(xs == xs)", &["[int]"]);
    fails("fn f() { print(total) }\nlet total = 1\nf()", &["total", "parameter"]);
}

#[test]
fn a_loop_that_only_ends_by_returning_needs_no_return_after_it() {
    prints("fn f(n: int) -> int {\n  var i = 0\n  while true {\n    i += 1\n    if i * i > n { return i }\n  }\n}\nprint(f(50))", "8");
    // A `break` in an inner loop doesn't leave the outer one, and a const is the same as `true`.
    prints("const on = true\nfn f() -> int {\n  var n = 0\n  while on {\n    for i in 0..9 { if i == 2 { break }; n += 1 }\n    for x in [1] { break }\n    while true { break }\n    if n > 5 { return n } else { continue }\n  }\n}\nprint(f())", "6");
    prints("fn f(a: bool) -> text { if a { while true { return \"in\" } } else { return \"out\" } }\nprint(f(true) + f(false))", "inout");
    for body in [
        "while true { break }",
        "while true { if 1 < 2 { return 1 } else { if 2 < 3 { break } } }",
        "while 1 < 2 { return 1 }",
        "while false { return 1 }",
        "while not false { return 1 }",
        "for i in 0..9 { return i }",
        "for i in 0..9 { while true { return i } }",
        "if 1 < 2 { while true { } }",
    ] {
        fails(&format!("fn f() -> int {{ {body} }}"), &["missing-return"]);
    }
}

#[test]
fn syntax_mistakes() {
    fails("print(1", &["`)`"]);
    fails("let = 5", &["name"]);
    fails("print(\"abc)", &["never closed"]);
    fails("let x = 99999999999999999999", &["too big"]);
    fails("let x = 1 let y = 2", &["new line"]);
    fails("fn f() {\nprint(1)\n", &["`}`"]);
    fails("print(\"{1 +}\")", &["app.tuk:1"]);
    fails("let x = 5 $ 3", &["`$`"]);
}

#[test]
fn absurd_nesting_is_an_error_not_a_crash() {
    fails(&format!("print({}1{})", "(".repeat(50_000), ")".repeat(50_000)), &["nested too deeply"]);
    fails(&format!("print({}1)", "-".repeat(50_000)), &["nested too deeply"]);
    fails(&format!("print(1{})", " + 1".repeat(50_000)), &["too long"]);
    fails(&"if true {\n".repeat(50_000), &["nested too deeply"]);
    fails(&format!("let x: {}int = 1", "[".repeat(50_000)), &["nested too deeply"]);
}

#[test]
fn windows_line_endings_comments_and_bom() {
    prints("\u{feff}# a comment\r\nlet x = 1 # another\r\nprint(\r\n  x +\r\n  1\r\n)\r\n", "2");
}

// ---- the command itself

#[test]
fn check_reports_without_running() {
    let o = tuktuk("check", "print(1)");
    assert_eq!((o.out.contains("ok"), o.out.starts_with('1'), o.code), (true, false, 0));
    assert_eq!(tuktuk("check", "print(x)").code, 1);
}

#[test]
fn missing_files_and_bad_usage() {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tuktuk"));
    cmd.args(["run", "no-such-file.tuk"]);
    let o = finish(cmd);
    assert_eq!(o.code, 1);
    assert!(o.err.contains("no-such-file.tuk"));
    assert_eq!(finish(Command::new(env!("CARGO_BIN_EXE_tuktuk"))).code, 2);
}

#[test]
fn build_makes_one_exe_that_runs_alone() {
    let dir = temp_dir();
    let source = dir.join("hello.tuk");
    std::fs::write(&source, "print(\"สวัสดี {1 + 1}\")\nlet z = 0\nprint(1 / z)").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tuktuk"));
    cmd.arg("build").arg(&source);
    let built = finish(cmd);
    assert_eq!((built.err.as_str(), built.code), ("", 0));
    std::fs::remove_file(&source).unwrap();

    let exe = dir.join(format!("hello{}", std::env::consts::EXE_SUFFIX));
    let o = finish(Command::new(&exe));
    assert_eq!((o.out.trim_end(), o.code), ("สวัสดี 2", 1));
    assert!(o.err.contains("hello.tuk:3"), "{}", o.err);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- random programs, with Rust as the judge

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// A random expression over `a`, `b`, `c`, with the answer Rust gives for it (`None`: must stop with an error).
fn expression(r: &mut Random, vars: &[i64; 3], depth: u32) -> (String, Option<i64>) {
    if depth == 0 || r.below(6) == 0 {
        return match r.below(5) {
            0..=2 => {
                let i = r.below(3) as usize;
                (["a", "b", "c"][i].into(), Some(vars[i]))
            }
            3 => {
                let n = r.below(20) as i64;
                (n.to_string(), Some(n))
            }
            _ => {
                let n = (r.below(1 << 62)) as i64;
                (n.to_string(), Some(n))
            }
        };
    }
    if r.below(8) == 0 {
        let (s, v) = expression(r, vars, depth - 1);
        return (format!("(-{s})"), v.and_then(i64::checked_neg));
    }
    let (ls, l) = expression(r, vars, depth - 1);
    let (rs, rv) = expression(r, vars, depth - 1);
    let op = ["+", "-", "*", "/", "%"][r.below(5) as usize];
    let both = l.zip(rv);
    let value = both.and_then(|(l, r)| match op {
        "+" => l.checked_add(r),
        "-" => l.checked_sub(r),
        "*" => l.checked_mul(r),
        "/" => l.checked_div(r),
        _ if r == 0 => None,
        _ => Some(l.wrapping_rem(r)),
    });
    (format!("({ls} {op} {rs})"), value)
}

#[test]
fn random_arithmetic_matches_rust() {
    let mut r = Random(0x7a6b_7261);
    let (mut source, mut calls, mut expected) = (String::new(), String::new(), String::new());
    let (mut good, mut bad) = (0, 0);
    while good < 400 || bad < 25 {
        let vars = [r.below(40) as i64 - 20, r.below(1 << 40) as i64 - (1 << 39), [0, 1, -1, i64::MAX, i64::MIN, 7][r.below(6) as usize]];
        let (text, value) = expression(&mut r, &vars, 4);
        let function = format!("fn f{good}(a: int, b: int, c: int) -> int {{ return {text} }}\n");
        // The lowest int can't be written directly.
        let c = if vars[2] == i64::MIN { "-9223372036854775807 - 1".into() } else { vars[2].to_string() };
        let call = format!("print(f{good}({}, {}, {c}))\n", vars[0], vars[1]);
        match value {
            Some(v) if good < 400 => {
                source += &function;
                calls += &call;
                expected += &format!("{v}\n");
                good += 1;
            }
            None if bad < 25 => {
                fails(&(function + &call), &["app.tuk:1"]);
                bad += 1;
            }
            _ => {}
        }
    }
    prints(&(source + &calls), expected.trim_end());
}

/// What a call can give besides its value, in every type that has a way of its own back.
const FAILING: &str = r#"struct Item { name: text, tags: [text] }
fn whole(n: int) -> int or error { if n < 0 { return error("{n} is below 0") }; return n }
fn part(n: int) -> float or error { if n < 0 { return error("no part") }; return 0.5 }
fn yes(n: int) -> bool or error { if n < 0 { return error("no yes") }; return n > 5 }
fn words(n: int) -> [text] or error { if n < 0 { return error("no words to be found") }; return ["a word that is long"; n] }
fn item(n: int) -> Item or error {
  let tags = words(n) else problem { return error("item: {problem}") }
  return Item(name: "item number {n}", tags: tags)
}
fn note(var log: [text], n: int) or error {
  push(log, "note {n}")
  if n < 0 { return error("a bad note") }
}
"#;

#[test]
fn a_failed_call_gives_another_value() {
    let give = |code: &str, expected: &str| prints(&format!("{FAILING}{code}"), expected);
    give("print(whole(3) else 9)\nprint(whole(-3) else 9)", "3\n9");
    give("print(part(1) else 2)\nprint(part(-1) else 2)", "0.5\n2.0");
    give("print(yes(9) else false)\nif (yes(-1) else true) { print(1) } else { print(2) }", "true\n1");
    give("print(words(1) else [])\nlet spare = [\"spare\"]\nprint(words(-1) else spare)\nprint(spare)", "[\"a word that is long\"]\n[\"spare\"]\n[\"spare\"]");
    give("print((item(-1) else item(1) else Item(name: \"x\", tags: [])).name)\nprint(item(-1) else Item(name: \"none\", tags: []))", "item number 1\nItem(name: \"none\", tags: [])");
    // Only worked out when it is needed, and the first one that works ends it.
    give("fn loud(n: int) -> int { print(\"loud\"); return n }\nprint(whole(1) else loud(2))\nprint(whole(-1) else whole(-2) else loud(3))", "1\nloud\n3");
    give("print(1 + (whole(-1) else 5) * 2 + (whole(4) else 0))\nprint(\"{whole(-1) else 7}!\")\nlet x = whole(-1) else if (yes(1) else true) { 1 } else { 2 }\nprint(x)", "15\n7!\n2");
}

#[test]
fn a_block_runs_when_a_call_fails() {
    let give = |code: &str, expected: &str| prints(&format!("{FAILING}{code}"), expected);
    give("for n in -1..2 {\n  let w = whole(n) else problem { print(problem); continue }\n  print(w)\n}", "-1 is below 0\n0\n1");
    give("fn first(n: int) -> text {\n  let it = item(n) else problem { return problem }\n  return it.name\n}\nprint(first(2))\nprint(first(-2))", "item number 2\nitem: no words to be found");
    // A variable that is there already keeps its value.
    give("var n = 5\nn = whole(-1) else { print(n) }\nn += whole(2) else { }\nn += whole(-2) else { }\nprint(n)", "5\n7");
    give("var w = [\"one that is long enough\"]\nw = words(-1) else { push(w, \"two\") }\nprint(w)\nw = words(1) else { }\nprint(w)", "[\"one that is long enough\", \"two\"]\n[\"a word that is long\"]");
    give("var it = Item(name: \"a\", tags: [])\nit.tags = words(1) else { }\nit.tags = words(-1) else problem { it.name = problem }\nvar all = [it]\nall[0] = item(-1) else { }\nall[0].tags = words(-1) else { print(\"kept\") }\nprint(all)", "kept\n[Item(name: \"no words to be found\", tags: [\"a word that is long\"])]");
    // What a function changed before its error stays.
    give("var log: [text] = []\nnote(var log, 1) else { print(\"never\") }\nnote(var log, -1) else problem { print(problem) }\nnote(var log, -2) else { }\nprint(log)", "a bad note\n[\"note 1\", \"note -1\", \"note -2\"]");
    give("fn count(var n: int) or error { n += 1; if n > 1 { return error(\"full\") } }\nvar n = 0\nfor i in 0..3 { count(var n) else { } }\nprint(n)", "3");
    // Only the block needs `old`, so it can't move to `new`.
    give("var old = [\"a long one that moves\"]\nvar new = old\npush(new, \"b\")\nnote(var new, -1) else { print(old) }\nprint(len(new))", "[\"a long one that moves\"]\n3");
    // What only one of the two ways has checked isn't known after them.
    for code in ["let a = whole(1)", "n = whole(1)", "xs[5] = whole(-1)"].iter().zip(["else { print(xs[5]); return 0 }", "else { print(xs[5]) }", "else { }"]).map(|(call, block)| format!("{call} {block}")) {
        let source = format!("{FAILING}fn f(var xs: [int]) -> int {{\nvar n = 0\n{code}\nreturn n + xs[5]\n}}\nvar xs = [1]\nprint(f(var xs))");
        fails(&source, &["index-out-of-range", "return n + xs[5]"]);
    }
    // The name is only known in the block, and hides nothing after it.
    give("var log = [\"x\"]\nlet problem = 1\nnote(var log, 1) else problem { print(problem) }\nprint(problem)", "1");
}

#[test]
fn errors_are_handled_where_they_happen() {
    let bad = |code: &str, parts: &[&str]| fails(&format!("{FAILING}{code}"), parts);
    for code in ["let a = whole(1)", "note(var log, 1)", "print(whole(1))", "let a = whole(1) + 1", "print(whole(whole(1)) else 0)", "let a = whole(1) else whole(2)", "if yes(1) { }", "let l = [whole(1)]"] {
        bad(&format!("var log = [\"x\"]\n{code}"), &["unhandled-error", "can fail"]);
    }
    bad("let a = len(\"x\") else 0", &["cannot-fail", "`len` can't fail"]);
    bad("let a = 1 + whole(1) else 0", &["cannot-fail", "(read() else 0)"]);
    bad("let a = try len(\"x\")", &["cannot-fail", "leave out `try`"]);
    bad("let a = try whole(1) else 0", &["cannot-fail", "use one of the two"]);
    bad("let a = try 5", &["cannot-fail", "`1 + try read()`"]);
    bad("fn f() -> int { return try whole(1) }", &["try-not-allowed", "`or error`"]);
    bad("fn f() -> int { return whole(1) }", &["unhandled-error", "write `whole(...) else problem"]);
    bad("fn f() -> int or error { return whole(1) }", &["unhandled-error", "`try whole(...)` to pass the error on"]);
    bad("let a = whole(1)", &["unhandled-error", "`try whole(...)` to stop the program"]);
    bad("try { whole(1) } catch { }", &["error[syntax]", "there is no `catch`"]);
    bad("let try = 1", &["error[syntax]"]);
    bad("let a = 5 else { }", &["cannot-fail"]);
    bad("var log = [\"x\"]\nprint(note(var log, 1) else 0)", &["no-value", "`else { }`"]);
    bad("let a = whole(1) else { print(1) }", &["else-must-leave", "no function or loop"]);
    bad("for i in 0..2 { var a = whole(1) else { if i > 0 { break } } }", &["else-must-leave", "`return`, `break` or `continue`"]);
    bad("let a = whole(1) else a { print(a) }\nprint(b)", &["else-must-leave", "unknown-name"]);
    bad("fn f() -> int { return error(\"x\") }", &["error-not-returned", "`-> int or error`"]);
    bad("fn f() { return error(\"x\") }", &["error-not-returned", "write `or error`"]);
    bad("let e = error(\"x\")", &["error-not-returned", "isn't a value"]);
    bad("fn f() or error { return error(5) }", &["type-mismatch", "expected text"]);
    bad("fn f() -> int or error { }", &["missing-return"]);
    bad("fn error() { }", &["already-defined"]);
    // Nothing here could be read in two ways.
    for (code, part) in [("let a = whole(1) else 0 + 1", "only one value after `else`"), ("let a = whole(1) else 0 == 1", "only one value"), ("if whole(1) else 0 > 1 { }", "put parentheses"), ("while yes(1) else false { }", "put parentheses"), ("let a = whole(1)\nelse 0", "on the line of the call"), ("let a: int or error = 1", "only the result of a function"), ("fn f(a: int or error) { }", "only the result of a function"), ("struct S { a: int or error }", "only the result of a function"), ("fn f() -> int or text { }", "expected `error` after `or`")] {
        bad(code, &["error[syntax]", part]);
    }
    prints(&format!("{FAILING}let error = 4\nprint(error)"), "4");
}

#[test]
fn try_passes_an_error_on() {
    let give = |code: &str, expected: &str| prints(&format!("{FAILING}{code}"), expected);
    give("fn sum(a: int, b: int) -> int or error { return try whole(a) + try whole(b) * 2 }\nprint(sum(1, 2) else 0)\nprint(sum(1, -2) else 0)\nprint(try sum(3, 4))", "5\n0\n11");
    give("fn b(n: int) or error { try c(n); print(\"b\") }\nfn c(n: int) or error { if n == 0 { return error(\"zero\") }; if n > 5 { return }; try b(n - 1) }\nb(9) else { }\nb(2) else problem { print(problem) }", "b\nzero");
    give("print((try item(2)).tags[1])\nprint(try words(1))", "a word that is long\n[\"a word that is long\"]");
    // Outside every function it stops the program, and shows where the error comes from.
    let o = tuktuk("run", &format!("{FAILING}print(1)\ntry whole(-4)\nprint(2)"));
    assert_eq!((o.out.trim_end(), o.code), ("1", 1));
    assert!(o.err.starts_with("error[stopped-by-error]: -4 is below 0\n") && o.err.contains(".tuk:2\n"), "{}", o.err);
    // `else` is for the error of its own call only.
    fails(&format!("{FAILING}whole(try whole(-1)) else {{ print(9) }}"), &["stopped-by-error"]);
    give("fn f() -> int or error { let n = whole(try whole(-1)) else 5; return n }\nprint(f() else 7)", "7");
}

/// A debug build checks at the end that everything was freed once.
#[test]
fn try_frees_what_was_half_done() {
    let long = "\"a text that is long {n}\"";
    for half in [
        format!("return [{long}, str(try whole(n))]"),
        format!("return [{long} + str(try whole(n))]"),
        format!("return [Item(name: {long}, tags: [{long}, str(try whole(n))]).name]"),
        format!("return both([{long}], {long}, try whole(n))"),
        format!("return [{long}; try whole(n)]"),
        format!("return [[{long}]; try whole(n)][0]"),
        format!("return [[{long}], [{long}]][try whole(n)]"),
        format!("return [Item(name: {long}, tags: [{long}])][try whole(n - 1)].tags"),
        format!("if {long} == str(try whole(n)) {{ }}; return []"),
        format!("let kept = [{long}]; let more = kept; return [more[0], str(try whole(n))]"),
        format!("var kept = [{long}]; kept = both(kept, {long}, try whole(n)); return kept"),
        format!("for i in 0..2 {{ let part = [i, try whole(n)]; let all = [{long}]; for w in both(all, w_of(n), 1) {{ try whole(n - i) }} }}; return []"),
        format!("let it = Item(name: {long}, tags: try words(n)); return it.tags"),
    ] {
        let source = format!("{FAILING}fn w_of(n: int) -> text {{ return {long} }}\nfn both(a: [text], b: text, n: int) -> [text] {{ return [a[0], b] }}\nfn f(n: int) -> [text] or error {{ {half} }}\nprint(len(f(-1) else []))\nprint(len(f(1) else [\"x\"; 9]) < 9)");
        prints(&source, "0\ntrue");
    }
    // The caller's list is there again, also when a new one was on its way or it had moved.
    for change in ["xs = both(xs, xs[0], try whole(n))", "xs = [xs[0], str(try whole(n))]", "let old = xs; xs = [old[0], str(try whole(n))]", "xs = try words(n)", "let old = xs; try whole(n); xs = old", "let it = Item(name: \"x\", tags: xs); try whole(n); xs = it.tags", "xs = [Item(name: \"x\", tags: xs).tags[0], str(try whole(n))]"] {
        let source = format!("{FAILING}fn both(a: [text], b: text, n: int) -> [text] {{ return [a[0], b] }}\nfn f(var xs: [text], n: int) or error {{ {change} }}\nvar xs = [\"the first one there is\"]\nf(var xs, -1) else {{ }}\nprint(xs)\nf(var xs, 1) else {{ print(\"never\") }}\nprint(len(xs) > 0)");
        prints(&source, "[\"the first one there is\"]\ntrue");
    }
}

#[test]
fn text_becomes_a_number_or_an_error() {
    for text in ["0", "7", "-7", "007", "-0", "9223372036854775807", "-9223372036854775808", "1234567890123", "999999999999999999", "-999999999999999999", "1000000000000000000", "00000000000000000000000042"] {
        prints(&format!("print(try int(\"{text}\"))"), &text.parse::<i64>().unwrap().to_string());
    }
    for text in ["", "-", "--1", "+1", "1_000", "1.0", "12a", "0x10", "\u{e51}\u{e52}", "1\\n", "a text that is longer than seven"] {
        prints(&format!("print(int(\"{text}\") else -5)\nprint(float(\"{}\") else -5)", text.replace("1.0", "1.").replace("12a", ".5")), "-5\n-5.0");
    }
    for (text, value) in [("2", "2.0"), ("-0.5", "-0.5"), ("1.5e10", "15000000000.0"), ("1E-3", "0.001"), ("12e+1", "120.0"), ("0.1", "0.1"), ("1e-999", "0.0"), ("123456789012345678901234567890", "1.2345678901234568e29")] {
        prints(&format!("print(try float(\"{text}\"))"), value);
    }
    for text in ["nan", "inf", "1e", "1e+", "e5", "1.e5", "1 "] {
        prints(&format!("print(float(\"{text}\") else 0.25)"), "0.25");
    }
    // The reason says what was there.
    let say = "fn whole(s: text) -> text { let n = int(s) else problem { return problem }; return str(n) }\nfn part(s: text) -> text { let n = float(s) else problem { return problem }; return str(n) }\n";
    for (call, expected) in [("whole(\"12\")", "12"), ("whole(\"x\")", "`x` isn't a whole number"), ("whole(\"\")", "`` isn't a whole number"), ("whole(\" 12\")", "` 12` isn't a whole number, there is a space around it"), ("whole(\"9223372036854775808\")", "`9223372036854775808` is too big for an int"), ("part(\"1e999\")", "`1e999` is too big for a float"), ("part(\"half\")", "`half` isn't a number"), ("whole(\"ข้อความที่ยาวมากกว่าสี่สิบตัวอักษรแน่นอนเลยนะครับผม\")", "`ข้อความที่ยาวมากกว่าสี่สิบตัวอักษรแน่นอน...` isn't a whole number")] {
        let o = tuktuk("run", &format!("{say}print({call})"));
        if call.contains("ข้อ") { assert!(o.out.starts_with("`ข้อความ") && o.out.contains("...` isn't"), "{}", o.out) } else { assert_eq!(o.out.trim_end(), expected) }
    }
    fails("let n = 1\nlet s = \"many\"\nprint(\n  try int(s))", &["stopped-by-error", "`many` isn't a whole number", ".tuk:4"]);
    fails("print(int(\"5\"))", &["unhandled-error", "`int` can fail"]);
    fails("print(int(5.5) else 0)", &["cannot-fail", "`int` can't fail"]);
    fails("print(float(3) else 0)", &["cannot-fail"]);
    fails("print(int(true))", &["type-mismatch", "a float or text"]);
    fails("print(float(1.5))", &["type-mismatch", "already a float"]);
    prints("var total = 0\nfor word in [\"1\", \"x\", \"30\" + \"0\"] {\n  total += int(word + \"\") else { continue }\n}\nprint(total)", "301");
}
