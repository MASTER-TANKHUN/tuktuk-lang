<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/lockup-dark.svg">
  <img src="brand/lockup.svg" alt="Tuktuk" height="64">
</picture>

A small typed language that compiles to native code. The goal is a single `.exe` for Windows
that runs your API server and its database from one source file.

**Status: early.** The language core works, in `.tuk` files. The server and the database don't exist yet;
see [what comes next](#what-comes-next).

```
let สินค้า = ["ชาไทย", "กาแฟ", "ขนมปัง"]
let ราคา = [35, 45, 25]

fn discount(total: int) -> int {
  if total >= 400 { return total / 10 }
  return 0
}

for i in 0..len(สินค้า) {
  let total = ราคา[i] * 12
  print("{สินค้า[i]}: {total - discount(total)} บาท")
}
```

## Easy to learn, for people and for AI

`tuktuk check` finds every mistake at once, says how to fix each one, and can explain it:

```
error[mixed-types]: `*` can't mix int and text
 --> shop.tuk:3:7
  |
3 | print(ราคา * จำนวน)
  |       ^^^^^^^^^^^^
  = help: one side is text; if it is a number, write it without the quotes
  = learn: tuktuk explain mixed-types
```

- `tuktuk explain mixed-types` gives the reason, a wrong example and a right one.
- `tuktuk guide` prints the [whole language in one page](crates/cli/guide.txt), short enough to paste
  into an AI chat.
- `tuktuk check --json` gives tools and AI the same information as data.

The tests run every example in the guide and in the explanations, so they can't go out of date.

## Try it

You need [Rust](https://rustup.rs).

```
cargo build --release
target\release\tuktuk run examples\shop.tuk
target\release\tuktuk build examples\shop.tuk
```

`build` makes `shop.exe`, which runs on a computer without Tuktuk or Rust.

`tuktuk profile` runs a program and then shows how much CPU time each function used. It times every
function call, so the program runs much more slowly than with `run`.

## The language so far

| | |
|---|---|
| Types | `int` (64 bit), `float`, `bool`, `text`, lists such as `[int]`, and `struct` |
| Variables | `let` can't change, `var` can. `const` is one value the whole file can use. Names can be in any language |
| Values | A list or struct has one owner, so changing one never changes another. A function changes its caller's value only when both say `var` |
| Control | `if`/`else`, `while`, `for i in 0..10`, `for x in list`, `break`, `continue` |
| Built in | `print` `str` `len` `push` `pop` `swap` `min` `max` `abs` `int` `float` `sqrt` `clock` |

Integer overflow, division by zero, a bad index and endless recursion stop the program with a
message and a line number. They never give a wrong answer silently.

## Speed

Compared with the same programs in Rust (`rustc -O`) on a Ryzen 7 7700X. Tuktuk's times include
compiling the program. Lower is better; run `python bench/run.py` to repeat it.

| | Tuktuk | Rust | Rust with overflow checks | Tuktuk / Rust |
|---|---:|---:|---:|---:|
| matrix | 0.021 s | 0.091 s | 0.131 s | 0.23x |
| mandelbrot | 0.163 s | 0.151 s | 0.173 s | 1.08x |
| fib | 0.533 s | 0.418 s | 0.738 s | 1.27x |
| collatz | 0.334 s | 0.254 s | 0.451 s | 1.31x |
| sieve | 0.185 s | 0.139 s | 0.181 s | 1.33x |

`matrix` is faster because Tuktuk recognizes loops such as `c[a + j] += x * b[d + j]` and runs them with
AVX2. The Rust program is written with the same indexed loops. Rewritten with iterators it takes 0.035 s,
and 0.020 s when Rust may use AVX2 as well.

A larger program with seven algorithms, [city.tuk](bench/city/city.tuk), takes 0.226 s, compared with 0.191 s
in Rust. Run `python bench/city/run.py` to repeat it.

## Known limits

- Long texts and most lists are never freed while a program runs. Only a list made with `[value; count]`
  inside a loop and not kept anywhere else reuses its memory. This is the next thing to fix.
- No maps, modules or file access yet. A struct can't hold another struct directly.
- Only tested on 64-bit Windows.

## What comes next

In this order, because each step needs the ones before it:

1. Errors a program can handle, memory that is freed while it runs, maps and files.
2. A limit on memory and time for each task, so one failure doesn't stop the others.
3. A database engine, written from scratch for Tuktuk.
4. An HTTP server, and one command to install a program as a Windows service.
5. More speed: several cores and more uses of AVX2.

## How it works

`lexer` → `parser` → `checker` → `codegen` ([Cranelift](https://cranelift.dev)) → native code.
Tests run whole programs through the real command. One generates random arithmetic and compares
every answer with Rust's; another feeds 30,000 broken programs to the compiler and requires an
error message instead of a crash.

```
cargo test
```

## License

[MIT](LICENSE)
