# Building and checking Banang on Windows

Banang has so far been built and tested on Linux x86-64 only. The code uses no platform-specific parts and Cranelift supports Windows, but that is a belief, not a result. This page is how to turn it into a result.

## Option A: no installation (GitHub Actions)

1. Put this folder in a GitHub repository (the folder that contains `Cargo.toml` must be the repository root).
2. Push. The workflow in `.github/workflows/ci.yml` builds, tests and self-checks on Windows, Linux and macOS.
3. Open the repository's **Actions** tab. Each of the three jobs should be green. If the Windows job is red, open it and copy the failing step's output.
4. The finished `bn.exe` is attached to each run as an artifact (`bn-windows-latest`), so you can also download and try it.

## Option B: on your own Windows 11 machine

1. Install Rust from <https://rustup.rs> (accept the defaults; this selects the MSVC toolchain).
2. Install **Visual Studio Build Tools** with the **Desktop development with C++** workload. Rust needs its linker. (rustup tells you this if it is missing.)
3. Open PowerShell in the project folder and run:

```
cargo build --release
cargo test --release
.\target\release\bn.exe doctor
.\target\release\bn.exe bench examples\bench\fib.bn
```

4. Do not run `cargo update` (see "Pinned dependencies" in `native.md`). If you use the lockfile as shipped, `cargo build --release --locked` is safest.

## What `bn doctor` checks

It runs 12 checks on your machine and prints one line each:

- native code compiles and runs for recursion, loops, floats, arrays and printing, and gives the same results as the tree-walking interpreter and the VM
- error cases (integer overflow, index out of range, division at the minimum integer, recursion depth 9,999 and 10,000) give the same messages on all three engines
- the **native tier actually engaged** (a `[FAIL] ... native code was not used` line means it silently fell back, which would mean the JIT does not work on that machine)
- `bn build` produces an executable that runs by itself

If any line says `FAIL`, copy the whole report. If the build itself fails, copy the first error.

## Things that could go wrong on Windows (not yet observed)

- **A dependency fails to build** with a newer Rust. The lockfile pins what worked on Rust 1.75; a much newer compiler may reject something old. The error text says which crate.
- **Windows Defender or Smart App Control** may block or quarantine a freshly built executable, and `bn build` output in particular, because it is an unsigned program that generates machine code at run time. If an executable disappears or will not start, check Windows Security protection history.
- **Memory permissions for the JIT.** Cranelift uses `VirtualAlloc`/`VirtualProtect`; this should work, but a restrictive security product could refuse. `bn run --no-native` avoids the JIT entirely.
- **Deep recursion** runs on a 256 MB thread. That is virtual address space, committed as used, and should be fine; `bn doctor` tests depth 9,999.
- Line endings: source files with Windows line endings (`\r\n`) are expected to work, but this has not been tested; the lexer is the place to look.
