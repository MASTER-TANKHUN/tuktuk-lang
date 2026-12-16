"""Runs the same big program in Tuktuk, Rust, Go and Python, and compares answers and times.

    python bench/city/run.py

Every language must print the same answers. Times are the best of 10 runs, 2 for Python.
The parts are timed inside each program; "whole process" also includes starting it, which for
Tuktuk includes compiling. A language that isn't installed is skipped.
"""

import pathlib
import shutil
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = ROOT / "bench" / "out"
PARTS = ["shortest paths", "best tour", "max flow", "traffic jams", "longest repeat", "fares", "prices"]


def commands():
    OUT.mkdir(exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
    found = {"Tuktuk": [ROOT / "target/release/tuktuk", "run", HERE / "city.tuk"]}
    subprocess.run(["rustc", "-O", HERE / "city.rs", "-o", OUT / "city-rust.exe"], check=True)
    found["Rust"] = [OUT / "city-rust.exe"]
    if shutil.which("go"):
        subprocess.run(["go", "build", "-o", OUT / "city-go.exe", HERE / "city.go"], check=True)
        found["Go"] = [OUT / "city-go.exe"]
    found["Python"] = [sys.executable, HERE / "city.py"]
    return found


def measure(command, runs):
    best, answers = [float("inf")] * 8, set()
    for _ in range(runs):
        start = time.perf_counter()
        lines = subprocess.run(command, check=True, capture_output=True, text=True).stdout.splitlines()
        times = [float(line.split()[2]) for line in lines if line.startswith("time")]
        times.append(time.perf_counter() - start)
        best = [min(pair) for pair in zip(best, times, strict=True)]
        answers.add("\n".join(line for line in lines if not line.startswith("time")))
    assert len(answers) == 1, f"different answers between runs: {answers}"
    return best, answers.pop()


def main():
    results = {name: measure(command, 2 if name == "Python" else 10) for name, command in commands().items()}
    answers = {name: answer for name, (_, answer) in results.items()}
    if len(set(answers.values())) != 1:
        sys.exit("\n\n".join(f"{name}:\n{answer}" for name, answer in answers.items()))
    print(f"all of {', '.join(answers)} agree:\n{answers['Tuktuk']}\n")
    print(f"{'milliseconds':16}" + "".join(f"{name:>10}" for name in results) + "   Tuktuk / Rust")
    for i, part in enumerate([*PARTS, "whole process"]):
        row = [times[i] * 1000 for times, _ in results.values()]
        ratio = results["Tuktuk"][0][i] / results["Rust"][0][i]
        print(f"{part:16}" + "".join(f"{ms:10.1f}" for ms in row) + f"{ratio:15.2f}x")


if __name__ == "__main__":
    main()
