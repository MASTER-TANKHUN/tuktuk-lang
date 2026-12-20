"""Runs random programs through two compilers. Any difference in output or error is a bug.

    python fuzz.py <old tuktuk.exe> <new tuktuk.exe> <first seed> <how many>

Programs that differ are kept in the folder fuzz-failures. The same seed gives the same program.
"""
import random, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

OLD, NEW = sys.argv[1:3]
BIG = [0, 1, 2, 3, 5, 7, -1, -2, 2**62, 2**63 - 1, -(2**63 - 1), 3074457345618258602, 3074457345618258603, 100]


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0

    def name(self, p):
        self.n += 1
        return f"{p}{self.n}"

    def num(self):
        return str(self.r.choice(BIG if self.r.random() < 0.02 else [0, 1, 2, 3, 4, 5]))

    def i(self, s, d=2):
        r = self.r
        if d == 0 or r.random() < 0.3:
            return r.choice(s["int"]) if s["int"] and r.random() < 0.75 else self.num()
        k = r.random()
        if k < 0.6:
            return f"({self.i(s, d-1)} {r.choice(['+', '-', '*', '+', '-'])} {self.i(s, d-1)})"
        if k < 0.75:
            return f"({self.i(s, d-1)} {r.choice(['/', '%'])} {r.choice(['2', '3', '7', '2', '3', '7', '5', self.i(s, 0)])})"
        if k < 0.9:
            return f"{r.choice(s['li'])}[{self.idx(s)}]"
        return f"len({r.choice(s['li'] + s['lb'] + s['lf'])})"

    def idx(self, s):
        r = self.r
        loops = s["loop"]
        if loops and r.random() < 0.8:
            j = r.choice(loops)
            k = r.random()
            if k < 0.7:
                return j
            if k < 0.97:
                c = r.choice(["0", "1", "2", "(1 + 1)", "(2 - 1)", "z", "z * 2"])
                return f"{c} + {j}" if k < 0.85 else f"{j} + {c}"
            return f"{self.i(s, 1)} + {j}"
        return r.choice("0123") if r.random() < 0.97 else self.i(s, 1)

    def b(self, s, d=2):
        r = self.r
        k = r.random()
        if d and k < 0.35:
            return f"({self.b(s, d-1)} {r.choice(['and', 'or'])} {self.b(s, d-1)})"
        if d and k < 0.45:
            return f"not {self.b(s, d-1)}"
        if k < 0.6:
            return f"{r.choice(s['lb'])}[{self.idx(s)}]"
        if k < 0.7 and s["int"]:
            return f"{r.choice(s['int'])} % 2 == 0"
        return f"{self.i(s, 1)} {r.choice(['<', '<=', '>', '>=', '==', '!='])} {self.i(s, 1)}"

    def f(self, s):
        r = self.r
        return r.choice(["1.5", "0.25", f"{r.choice(s['lf'])}[{self.idx(s)}]", f"{r.choice(s['lf'])}[{self.idx(s)}] * 0.5 + 1.0"])

    def block(self, s, d, pad):
        s = {k: list(v) for k, v in s.items()}
        return "".join(self.stmt(s, d, pad) for _ in range(self.r.randint(1, 4)))

    def stmt(self, s, d, pad):
        r = self.r
        k = r.random()
        if k < 0.12:
            e, v = self.i(s), self.name("v")
            s["int"].append(v); s["var"].append(v)
            return f"{pad}var {v} = 0 + {e}\n"
        if k < 0.24 and s["var"]:
            return f"{pad}{r.choice(s['var'])} {r.choice(['=', '+=', '-='])} {self.i(s)}\n"
        if k < 0.36:
            return f"{pad}{r.choice(s['li'])}[{self.idx(s)}] {r.choice(['=', '+=', '*='])} {self.i(s)}\n"
        if k < 0.43:
            return f"{pad}{r.choice(s['lb'])}[{self.idx(s)}] = {self.b(s, 1)}\n"
        if k < 0.50:
            return f"{pad}{r.choice(s['lf'])}[{self.idx(s)}] = {self.f(s)}\n"
        if k < 0.58 and s["var"]:
            v = r.choice(s["var"])
            return f"{pad}if {self.b(s, 1)} {{ {v} = {self.i(s)} }} else {{ {v} = {self.i(s)} }}\n"
        if k < 0.62:
            t = r.choice(["li", "lb", "lf"])
            x = {"li": self.i, "lb": self.b, "lf": self.f}[t](s)
            return f"{pad}if len({(l := r.choice(s[t]))}) < 12 {{ push({l}, {x}) }}\n"
        if k < 0.66 and s["fn"]:
            n = self.name("n")
            return f"{pad}let {n} = {self.i(s, 1)}; print({r.choice(s['fn'])}({n}, var {r.choice(s['li'])}))\n"
        if k < 0.70:
            return f"{pad}print(\"{{{self.i(s, 1)}}} {{{r.choice(s['lb'])}}} {{{r.choice(s['lf'])}}}\")\n"
        if k < 0.73:
            t = r.choice(["li", "lb", "lf"]); a = self.name("a"); s[t].append(a)
            return f"{pad}var {a} = {r.choice(s[t][:-1])}\n"
        if k < 0.75 and s["loop"]:
            return f"{pad}if {self.b(s, 1)} {{ {r.choice(['break', 'continue'])} }}\n"
        if d == 0:
            return f"{pad}print({self.i(s)})\n"
        if k < 0.92:
            j = self.name("j")
            inner = {a: list(v) for a, v in s.items()}
            inner["int"].append(j); inner["loop"].append(j)
            lo = r.choice(["0"] * 12 + ["1"] * 6 + ["-1", self.i(s, 1)])
            hi = r.choice(["3", "4", f"len({r.choice(s['li'])}) - 3", "5"])
            guard = ""
            if lo not in ("0", "1", "-1"):
                lo = f"({lo}) % 4"
            return f"{pad}for {j} in {lo}..{hi} {{\n{guard}{self.block(inner, d-1, pad+'  ')}{pad}}}\n"
        return f"{pad}if {self.b(s)} {{\n{self.block(s, d-1, pad+'  ')}{pad}}} else {{\n{self.block(s, d-1, pad+'  ')}{pad}}}\n"

    def program(self):
        r = self.r
        out, fns = "", []
        for _ in range(r.randint(0, 3)):
            f = self.name("f")
            s = dict(int=["p"], var=[], li=["xs"], lb=["qb"], lf=["qf"], loop=[], fn=list(fns))
            rec = f"  if p > 0 and p < 6 {{ return {f}(p - 1, var xs) + p }}\n" if r.random() < 0.5 else ""
            out += f"fn {f}(p: int, var xs: [int]) -> int {{\n  var qb = [true, false, true, true, false, false, true, true]\n  var qf = [0.5; 8]\n  let z = 1\n{rec}{self.block(s, 2, '  ')}  return {self.i(s)}\n}}\n"
            fns.append(f)
        out += "let z = 1\nvar li = [1, 2, 3, 4, 5, 6, 7, 8]\nvar lk = [0; 8]\nvar lb = [true, false, true, true, false, false, true, true]\nvar le: [bool] = []\nvar lf = [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5]\nvar x = 7\n"
        s = dict(int=["x"], var=["x"], li=["li", "lk"], lb=["lb"], lf=["lf"], loop=[], fn=fns)
        for _ in range(r.randint(3, 8)):
            out += self.stmt(s, 3, "")
        out += 'push(le, lb[0])\n'
        return out + "print(li); print(lk); print(lb); print(le); print(lf); print(x)\n"


def one(seed):
    src = Gen(seed).program()
    path = f"fuzz-failures/{seed}.tuk"
    open(path, "w").write(src)
    res = []
    for exe in (OLD, NEW):
        try:
            p = subprocess.run([exe, "run", path], capture_output=True, text=True, timeout=20)
            res.append((p.returncode, p.stdout, p.stderr))
        except subprocess.TimeoutExpired:
            res.append(("timeout", "", ""))
    kind = "clean" if res[0][0] == 0 else (res[0][2].split("]")[0][6:] if res[0][2] else str(res[0][0]))
    return seed, kind, res[0] == res[1], res


if __name__ == "__main__":
    import collections, os
    os.makedirs("fuzz-failures", exist_ok=True)
    start, count = int(sys.argv[3]), int(sys.argv[4])
    kinds, bad = collections.Counter(), []
    with ThreadPoolExecutor(8) as pool:
        for seed, kind, same, res in pool.map(one, range(start, start + count)):
            kinds[kind] += 1
            if not same:
                bad.append(seed)
                if len(bad) <= 6:
                    print("DIFF", seed, [(r[0], r[1][-80:], r[2][:200]) for r in res])
            else:
                os.remove(f"fuzz-failures/{seed}.tuk")
    print(kinds.most_common(), "differences:", len(bad), bad[:20])
