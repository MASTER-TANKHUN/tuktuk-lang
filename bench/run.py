"""Compares Tuktuk with the same programs written in Rust.

    python bench/run.py

Times are the whole process, so Tuktuk's include compiling the program. Each is the best of
5 runs. "Rust, checked" stops on integer overflow, as Tuktuk always does.
"""

import pathlib
import subprocess
import time

HERE = pathlib.Path(__file__).parent
OUT = HERE / "out"


def best(command):
    times = []
    for _ in range(5):
        start = time.perf_counter()
        output = subprocess.run(command, check=True, capture_output=True, text=True).stdout
        times.append(time.perf_counter() - start)
    return min(times), output


def main():
    OUT.mkdir(exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=HERE.parent, check=True)
    tuktuk = next((HERE.parent / "target/release").glob("tuktuk*[!d]"))
    print(f"{'':12}{'Tuktuk':>10}{'Rust':>10}{'checked':>10}{'vs Rust':>10}{'vs checked':>12}")
    for program in sorted(HERE.glob("*.tuk")):
        name = program.stem
        row, outputs = [], []
        for label, flags in (("rust", []), ("checked", ["-C", "overflow-checks=on"])):
            exe = OUT / f"{name}-{label}.exe"
            subprocess.run(["rustc", "-O", *flags, HERE / f"{name}.rs", "-o", exe], check=True)
            seconds, output = best([exe])
            row.append(seconds)
            outputs.append(output)
        seconds, output = best([tuktuk, "run", program])
        assert outputs == [output, output], f"{name}: different answers {outputs} {output}"
        rust, checked = row
        print(f"{name:12}{seconds:9.3f}s{rust:9.3f}s{checked:9.3f}s{seconds / rust:9.2f}x{seconds / checked:11.2f}x")


if __name__ == "__main__":
    main()
