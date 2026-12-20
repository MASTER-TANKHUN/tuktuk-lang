"""Compares two compilers on the shapes codegen treats specially. Any difference is a bug.

    python fuzz-aimed.py <old tuktuk.exe> <new tuktuk.exe> <first seed> <how many>
"""
import random, subprocess, sys, os, tempfile, concurrent.futures as cf
old, new, seed0, count = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
MAX = 2**63 - 1
EDGE = [0, 1, -1, 2, -2, 3, 5, 7, 9, MAX, MAX-1, -MAX, -MAX+1, MAX//3, MAX//3+1, -(MAX//3), -(MAX//3)-1, MAX//5, MAX//9, MAX//2, -(MAX//2)-1, 2**31, 2**53]
def num(r): return r.choice([str(r.randint(-9, 9)), str(r.choice(EDGE)), str(r.randint(-10**18, 10**18))])
def flt(r): return r.choice(["1.5", "-2.25", "0.1", "1.0e308", "-1.0e308", "3.0e-310", "0.0", "-0.0", "1.0e16", "(0.0 / 0.0)", "(1.0 / 0.0)"])
def rows(r):
    n = r.randint(1, 12); m = r.randint(1, 12); o = ["var a: [float] = []", "var b: [float] = []"]
    o += [f"push(a, {flt(r)})" for _ in range(n)] + [f"push(b, {flt(r)})" for _ in range(m)]
    if r.random() < .3: o.append("var c = a")
    else: o.append("var c = b")
    o += [f"let p = {r.choice([r.randint(-2, 6), r.randint(0, 3), r.choice(EDGE)])}", f"let q = {r.choice([r.randint(0, 3), r.choice(EDGE)])}", f"let k = {flt(r)}", f"let w = {r.randint(0, 5)}"]
    def ix(): return r.choice(["j", "p + j", "j + w", "w * 1 + j", "j + p * q", "p * w + j", "2 + j", "j + j", "w - j", "j * w + j", "w + j - 1"])
    lo, hi = r.choice([0, 0, 1, -1, 2, 5]), r.choice(["len(a)", "len(b)", str(r.randint(-1, 14)), "3"])
    s, t = r.choice("abc"), r.choice("abc")
    f = r.choice(["k", "1.5", "-0.0", "k", "a[0]"]); body = f"{s}[{ix()}] {r.choice(['+=', '-=', '+=', '-=', '=', '*='])} " + r.choice([f"{f} * {t}[{ix()}]", f"{t}[{ix()}] * {f}", f"{f} * {t}[{ix()}] + 1.0"])
    rep = r.randint(1, 3)
    return "\n".join(o + [f"for i in 0..{rep} {{", f"  for j in {lo}..{hi} {{", f"    {body}", "  }", "  print(a)", "}", "print(b)", "print(c)"])
def scratch(r):
    ty, val, other = r.choice([("int", "i", "7"), ("bool", "i % 2 == 0", "true"), ("float", "0.5", "float(i)")])
    ops = [f"xs[i % 4] = {other}", "print(len(xs))", "for v in xs { print(v) }", "print(xs[0])", "print(xs)", "push(xs, xs[0])", "push(keep, xs)", "var ys = xs; ys[0] = " + other, "take(var xs)",
           "if i == 2 { continue }", "if i == 3 { break }", "let xs = [i; i]; print(len(xs))", "for k in 0..2 { var zs = [" + val + f"; k + i]; print(len(zs)); if len(zs) > 1 {{ zs[1] = {other}; print(zs[1]) }} }}", "print(xs[i])", "print(\"{xs}\")", "print(xs[len(xs) - 1])", "var g = [xs, xs]; g[0][0] = " + other + "; print(xs[0])", "let zs = xs; for v in zs { xs[1] = " + other + "; print(v) }"]
    size = r.choice(["4", "i + 4", "8 - i", "i", "5 - i * 2", "4", "n"])
    body = [f"var xs = [{val}; {size}]"] + r.sample(ops, r.randint(1, 5))
    loop = r.choice(["for i in 0..5 {", "for i in 0..n {"])
    f = [f"var keep: [[{ty}]] = []", "let n = 4", loop] + ["  " + b for b in body] + ["}", "print(keep)"]
    h = [f"fn take(var xs: [{ty}]) {{ xs[0] = xs[len(xs) - 1]; print(xs) }}"]
    if r.random() < .5:
        rec = r.random() < .5
        f = [f"fn work(d: int) -> int {{"] + f + (["if d > 0 { print(work(d - 1)) }"] if rec else []) + ["return len(keep)", "}", "print(work(2))", "print(work(1))"]
    return "\n".join(h + f)
def select(r):
    c = r.choice([2, 3, 5, 9, 3, 7, -3, 1, 10**9]); d = r.choice([0, 1, 1, 7, -1, MAX % 3, MAX % 5, 8, 100]); k, d2 = num(r), num(r); c0 = r.choice(["0", "0", k])
    if r.random() < .5: d2 = k
    forms = [f"if x % 2 == 0 {{ x = x / 2 }} else {{ x = {c} * x + {d} }}", f"if x % 2 == 0 {{\n x /= 2\n}} else {{\n x = {c} * x\n x = x + {d}\n}}", f"if x >= {k} {{ x -= {d2} }}", f"if x < {c0} {{ x += {d2} }}", f"if x > {k} {{ x = {d2} }} else {{ x = y }}",
             f"if y % 2 == 0 {{ x = x / 2 }} else {{ x = {c} * x + {d} }}", f"if x % 2 == 0 {{ x = x / 2 }} else {{ x = {c} * y + {d} }}", "if x > y and not (x == 3 or y / x > 2) { x = y } else { x = 1 }", f"if 10 / x > 2 or x % y == 1 {{ y = x }}", f"if f(x) and f(y) {{ x = y }} else {{ x = {k} }}"]
    o = ["fn f(v: int) -> bool { print(v); return v % 3 == 0 }", f"var x = {num(r)}", f"var y = {num(r)}"]
    for _ in range(r.randint(1, 5)): o += [r.choice(forms), "print(x)", "print(y)"]
    if r.random() < .4: o += ["var t = 0", f"while x != 1 and t < 60 {{ {forms[0]}; t += 1 }}", 'print("{x} {t}")']
    for _ in range(r.randint(0, 4)): o.append(r.choice([f"x = {num(r)}", f"x += {num(r)}", f"x = x * {num(r)} - x", f"x = -x", f"x = x / {num(r)}", f"x = {num(r)} % x", "x = y"]))
    return "\n".join(o + ["print(x)"])
def texts(r):
    w = ["", "a", "abc", "abcdef", "abcdefg", "abcdefgh", "ก", "กข", "กขค", "ที่", "😀", "😀abc", "\\n", "\\t\\\"", "0"]
    o = [f'var s = "{r.choice(w)}"', f'var t = "{r.choice(w)}"', "var l: [text] = []", "var b = [true, false]"]
    for _ in range(r.randint(3, 10)):
        o.append(r.choice(["s = s + t", "t = t + s", f's = "{r.choice(w)}"', f"t = str({num(r)})", f"s = str({r.choice([-999999, -1000000, 9999999, 10000000, 0, -1, 999999])})", "t = str(1 == 1)", f"s = str({flt(r)})", "push(l, s)", "print(s == t)", "print(len(s))", 'print("{s}{t}")', "print(l)", 'print(s != "" + t)', "push(b, s == t)", "print(b)", "let bb = [b, b]; print(bb)", "print([s, t])", "s = str(b)", "if len(s) > 60 { s = t }", "b[0] = not b[1]"]))
    return "\n".join(o + ["print(s)", "print(t)", "print(l)", "for v in b { print(v) }"])
def recur(r):
    b = r.choice([1, 2, 3]); bad = r.choice(["n", "n - 1", "n - 2", "n + 1"])
    return "\n".join(["var a = [3, 1, 4]", f"print(g({r.randint(0, 14)}, var a))", "print(a)", "fn g(n: int, var a: [int]) -> int {", f"  if n < {b} {{", f"    return {r.choice(['n', '1', '100 / (' + bad + ')', 'a[n]', 'a[n + 2]'])}", "  }", f"  a[n % 3] {r.choice(['+=', '-=', '*=', '='])} n", r.choice(["  var t = 0\n  for i in 0..2 { t += g(n - 1 - i, var a) }\n  return t", "  let p = g(n - 1, var a)\n  return p + g(n - 2, var a)", "  return n * g(n - 1, var a)", "  let p = g(n - 1, var a)\n  return p * 1000003 + a[0]", "  let r = g(n / 2, var a)\n  if r > 5 { return g(n - 3, var a) }\n  return r"]), "}"])
def overlap(r):
    n = r.randint(3, 20); w, a, b = r.randint(0, 4), r.randint(0, 5), r.randint(0, 5); lo = r.randint(0, 2)
    ix = lambda v: r.choice([f"j + {v}", f"{v} + j", f"p * {v} + j", f"j + p * {v}"])
    return "\n".join(["var a: [float] = []", f"for i in 0..{n} {{ push(a, float(i * 7 % 5 + 1) * 0.5) }}", f"var c = {r.choice(['a', 'a', '[0.5; 12]'])}", "let p = 1", f"let k = {r.choice(['1.5', '0.1', '-2.0'])}",
        f"for j in {lo}..{r.randint(lo, n + 1)} {{ {r.choice(['a', 'c'])}[{ix(a)}] {r.choice(['+=', '-='])} k * {r.choice(['a', 'c'])}[{ix(b)}] }}", "print(a)", "print(c)"])
def nested(r):
    ty, v, o = r.choice([("int", "d * 10 + i", "v"), ("bool", "i == d", "v"), ("float", "float(d)", "v")])
    call = r.choice(["if d > 0 { go(d - 1) }", "if d > 0 { other(d - 1) }", "if d > 0 and i == 1 { go(d - 1) }"])
    return "\n".join([f"go({r.randint(1, 4)})", "fn other(d: int) { go(d) }", "fn go(d: int) {", f"  for i in 0..{r.randint(1, 3)} {{", f"    let xs = [{v}; {r.choice(['d + 1', '3', 'i + 1', '5 - d'])}]", "    " + call, "    for v in xs { print(v) }", "    print(len(xs))", "    " + r.choice(["", call]), "    print(xs[0])", "  }", "}"])
KINDS = [rows, scratch, select, texts, recur, overlap, nested]
def run(exe, path):
    p = subprocess.run([exe, "run", path], capture_output=True, timeout=30); return p.returncode, p.stdout, p.stderr
tmp = tempfile.mkdtemp()
def one(i):
    r = random.Random(seed0 + i); kind = KINDS[i % len(KINDS)]; src = kind(r) + "\n"
    path = os.path.join(tmp, f"{i}.tuk"); open(path, "w", encoding="utf8", newline="\n").write(src)
    a, b = run(old, path), run(new, path)
    if a == b: os.remove(path)
    import re; err = (re.search(rb"error\[([a-z-]+)\]", a[2]) or [b"", b"none"])[1].decode()
    return kind.__name__ + " " + err, a == b, a[0], path, a, b
stats, bad = {}, []
with cf.ThreadPoolExecutor(12) as ex:
    for name, same, code, path, a, b in ex.map(one, range(count)):
        s = stats.setdefault(name, [0, 0, 0]); s[0] += 1; s[1] += code == 0; s[2] += not same
        if not same: bad.append((path, a, b))
print("kind: programs, finished without error, different"); [print(k, v) for k, v in stats.items()]
for p, a, b in bad[:4]: print("-----", p, "\n", open(p, encoding="utf8").read(), "\nOLD", a[0], a[1][-300:], a[2][-300:], "\nNEW", b[0], b[1][-300:], b[2][-300:])
