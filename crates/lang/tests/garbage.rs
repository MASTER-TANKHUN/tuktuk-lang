//! Whatever the input, the compiler answers with Ok or Err. It never panics.

const SEED: &str = r#"
fn area(w: float, h: float) -> float { return w * h }
let names = ["a", "ข", "c"]
var total = 0
for i in 0..len(names) { total += i; if total > 2 { break } }
while total > 0 { total -= 1 }
for n in names { print("{n}: {total + 1}") }
if not (area(2, 3.5) == 7.0) and true { print([0; 3]) } else { print(-1 % 2) }
"#;

#[test]
fn broken_source_never_panics() {
    let chars: Vec<char> = SEED.chars().collect();
    let extra: Vec<char> = "{}[]()\"\u{5c};:.,+-*/%=<>!#$\n\r\0 ก้😀09e_".chars().collect();
    let mut x = 88172645463325252u64;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    assert!(tuktuk_lang::check(SEED).is_ok(), "the starting program must be valid");
    let (mut rejected, mut compiled) = (0, 0);
    for _ in 0..30_000 {
        let mut s = chars.clone();
        for _ in 0..=next(4) {
            if s.is_empty() {
                break;
            }
            let at = next(s.len());
            match next(4) {
                0 => drop(s.remove(at)),
                1 => s.insert(at, extra[next(extra.len())]),
                2 => s[at] = extra[next(extra.len())],
                _ => s.truncate(at),
            }
        }
        let s: String = s.into_iter().collect();
        if let Err(errors) = tuktuk_lang::check(&s) {
            rejected += 1;
            for error in errors {
                error.render("x.tuk", &s);
                error.to_json("x.tuk", &s);
            }
        } else if compiled < 1000 {
            compiled += 1;
            assert!(tuktuk_lang::compile_only(&s).is_ok());
        }
    }
    assert!(rejected > 1000, "the mutations should break most programs");
    assert!(compiled > 500, "enough of them should still be valid to test the rest of the compiler");
}
