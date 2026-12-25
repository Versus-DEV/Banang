# Banang Native Tier Reference (M5, part 2 and 3)

`src/native.rs` compiles the numeric core of a program to machine code with [Cranelift](https://cranelift.dev). It is a **tier on top of the bytecode VM, not a replacement**: anything it cannot prove it handles exactly falls back to the VM, silently, and the program behaves the same either way. The interpreter stays the reference; the native tier must match it, including error messages.

It is on by default for `bn run`. `bn run --no-native` turns it off.

## What gets compiled

**Functions** whose parameters and every local are `int`, `float` or `bool`, built from:

- literals, local variables, `-x`, `not x`, `and` / `or` (short-circuit)
- `+ - * / %` and all comparisons, with Banang's rules (`/` is always float, int overflow is an error, int and float mix by widening to float)
- `if` / `else` (as statement or value), `while`, `for i in range(...)` with 1 to 3 int arguments, `return`
- calls to other compilable functions (including recursion and mutual recursion) and pipes into them
- builtins: `abs`, `min`, `max` (two arguments of the same type), `sqrt`, `pow`, `floor`, `ceil`, `round`, `idiv`, `int`, `float`, `trunc`, `sign`, `clamp`, and the math functions `sin cos tan asin acos atan sinh cosh tanh exp ln log10 log2 atan2 hypot` (they call the same Rust routines as the interpreter, so results are identical, with the same domain errors)
- **lambdas and closures** run natively when what they capture and what they are called with are numbers, because a lambda is an ordinary hidden function whose captured values are extra leading arguments
- **read-only arrays** of all-`int` or all-`float` elements, as function parameters or top-level variables: `len(xs)`, `xs[i]` (with the VM's exact out-of-range message), `for v in xs`, and `sum(xs)` for `int` arrays. Arrays are immutable in Banang, so the compiled code reads an unboxed copy; the copy is cached per array, so calling a function in a loop with the same array does not copy it again
- **output**: `print(...)` and `write(...)` with string literals, `int`, `float` and `bool` arguments, as a statement. Output is formatted by the same routines as the VM, buffered, and flushed at the end of the native call (or earlier, after 8 KB or 20 ms, when writing to the terminal), so it always comes out in the same order as on the VM, including before an error

**Top-level loops**: a `while` loop, or a `for ... in range(...)` loop, at the top level of a file. The VM reads the global variables the loop uses, runs the compiled loop on them, and writes the results back. Variables first assigned inside the loop, and loops that run zero times, leave the globals exactly as the VM would.

## What is not compiled (runs on the VM)

Tuples, records, maps, sets, `Option`/`Result`, format specifiers, methods and modules (code that uses these runs on the VM; a function that only does arithmetic on numbers still compiles even if the program also uses them), building or changing arrays (`xs[i] = v` is not native, and a native function cannot return, assign or compute with an array; `xs * 2` and `append` stay on the VM), arrays with mixed or non-numeric elements, `sum` of a `float` array (the VM returns `int` 0 for an empty one, so the type depends on the length), strings other than literals in `print`, interpolated strings, `eprint`, `input`, algebraic values, `match`, creating a closure (calling one is fine), reading a global variable from inside a function, reading a variable before it is assigned, a variable that changes type, an `if` whose branches have different types, `pow(int, variable)` (its result type depends on the value), and anything the VM would report as an error for a type reason. In practice: numeric code, including code that reads arrays and prints, is native; code that builds data structures is not.

## How it works

1. **Specialization on runtime types.** When the VM is about to call a user function and every argument is an `int`, `float` or `bool`, it asks the native tier for a version of that function for exactly those types, e.g. `fib(int)`. The version is compiled on first use and cached. `sq(3)` and `sq(2.5)` get two different compiled versions. Keying on what the VM actually sees means the native code follows the language's dynamic rules (an annotation `x: float` called with `3` runs as an `int`, as it does on the VM).
2. **Type solving.** Return types are found by trying `int`, `float`, `bool` for each function and keeping the guess that the body confirms. This handles recursion and mutual recursion. A function that can never return (unconditional infinite recursion with no base case) still compiles; it ends in the same "recursion limit exceeded" error.
3. **Definite assignment.** A variable may only be read where it is assigned on every path. This is what lets the compiled code ignore the VM's rule that an unset local falls back to a global of the same name.
4. **Errors.** Overflow, division by zero, `sqrt` of a negative, NaN in `min`/`max`, non-finite `int`/`round`, `range` too large and the 10,000-call recursion limit are checked in the compiled code. A failure records a code and the source position in a table, unwinds out of the native call tree, and the VM raises the same `RtError` the interpreter would. The depth counter is shared with the VM, so the recursion limit is exact (tested at 9,999, 10,000 and beyond).
5. **Calls.** Native-to-native calls use the machine calling convention with unboxed arguments. The VM calls in through a small generated thunk that takes arguments from a buffer.

## Inspecting the generated code

```
bn emit clif examples/bench/fib.bn           # Cranelift IR
bn emit asm  examples/bench/fib.bn           # machine code
bn emit asm  prog.bn --fn mean --args float,float
```

Without `--args`, each function is tried with all-`int` and then all-`float` parameters, and a line is printed for any combination that does not compile. `--fn` limits the output to one function. The `asm` listing is Cranelift's own text form of the final machine instructions (AT&T-style, with register names after allocation, plus `unwind` pseudo-lines); it needs no external disassembler. Top-level loops are compiled when the program runs, so they are not listed.

## `bn build`

```
bn build prog.bn -o prog          # prog.exe on Windows
```

Type-checks the program, then writes a single executable: a copy of `bn` with the program source appended. The result runs with no `bn` installation and no source file, using the VM and native tier like `bn run`. **This is a bundle, not ahead-of-time compilation**: the code is still compiled when the program starts (about 0.5 ms for `fib`), and the executable is about 10 MB because it contains the whole toolchain. True ahead-of-time output (an object file linked with the system linker) is possible with Cranelift but needs a linker on the user's machine; it is not done yet.

## Performance

Best of 9, shared cloud CPU, Linux (a slower and noisier run than the earlier ones, so compare the ratios). "VM" is `--no-native`.

| Benchmark | Tree-walking | VM | VM + native | Native vs VM |
|-----------|-------------:|---:|------------:|-------------:|
| `fib` (fib(27)) | 229 ms | 88 ms | 2.3 ms | 38x |
| `loops` (2M iterations, top-level) | 619 ms | 389 ms | 7.7 ms | 51x |
| `collatz` (nested loops, 30k calls) | 1326 ms | 707 ms | 26.7 ms | 26x |
| `arrays` (`filter`, `map`, `sum`, a loop, broadcasting; 300k items) | 210 ms | 162 ms | 81 ms | 2.0x |
| `match` (3000 tree inserts) | 72 ms | 24 ms | 24 ms | 1.0x |
| 200,000 `print` lines in a function | | 225 ms | 133 ms | 1.7x |

Numeric code is 25x to 50x faster than the VM. The `arrays` benchmark is only 2x because most of it is outside native code: `filter` and `map` call a compiled function once per item through the VM (about 60 ns each), and `xs * 2 + 1` builds new boxed arrays. `match` is unchanged: algebraic values are not native. Native compile latency is roughly 0.5 ms per small function; programs that never qualify pay nothing, because the JIT is only created when the first call or loop qualifies.

## Testing

The native tier is checked against both other engines on every test:

- 36 handwritten programs that must run natively and agree with the interpreter and the VM (every operator, builtin and type mix, recursion, nested loops, early returns)
- 25 programs for the error paths (overflow in add, sub, mul, neg and abs; `%` and `idiv` by zero and by -1 at the minimum integer; `sqrt` of a negative; `pow` overflow; NaN and infinity; recursion depth at the exact limit; `range` errors; errors inside nested calls and after earlier output)
- 18 programs that must **fall back** and still agree (arrays that are returned, assigned or mixed, `print` of an array, and so on)
- 21 top-level loop programs, including state left behind after zero iterations and variables first assigned inside a loop
- 21 array programs (bounds errors, empty arrays, float arrays, two arrays, binary search, the same array across many calls) and 7 top-level array loops
- 18 printing programs and 3 that must fall back (every type, separators, `write`, infinities and NaN, output before an error, arguments evaluated before printing, mixed VM and native output)
- 400 random scalar programs (half int, half float) 200 random top-level loops, 200 random array programs and 150 random printing programs. In the scalar set, all 400 reach native code; 240 finish normally and 160 end in a runtime error, and every one agrees.

Tests assert that native code was actually used (a call counter), so a silent fallback cannot make a test pass vacuously.

## Known limitations

- **Linux x86-64 only has been tested.** Cranelift supports Windows and ARM Macs and the code uses no platform-specific parts, but I have not built or run it on Windows or macOS. If `cargo build` fails on your machine, `bn run --no-native` is not available without building; please report the error.
- **Pinned dependencies.** Cranelift is pinned to 0.104 and the lockfile pins `indexmap` to 2.2.6, because newer releases of its dependencies need a newer Rust than the 1.75 I built with. A newer Rust works with the same lockfile. Do not run `cargo update` without checking.
- Floating-point `round` and `pow` and the float `%` call into Rust's own routines (so results are identical to the VM); `floor` and `ceil` use the CPU instruction.
- No optimization beyond what Cranelift does: no inlining, no loop unrolling, and every call checks the error flag and the recursion depth.
- Boxed values cross the boundary one call at a time: a loop on the VM that calls a native function 30,000 times pays the unboxing each time. Wrapping that loop in a top-level `for` (compiled as a loop) avoids it.
- The first call with a given array copies it into an unboxed buffer (about 1 ms for 300,000 elements); up to 16 arrays are kept. A mixed-type array is scanned once and remembered as not convertible.
- In direct mode, native output reaches the terminal in bursts (every 20 ms or 8 KB), not line by line; a program that prints a progress line and then computes for a long time inside one native call shows it up to 20 ms late, never out of order.

## Next

1. Native `map`, `filter` and broadcasting over unboxed arrays, and arrays as results (so a function can build one). This is what is left of the `arrays` gap.
2. Use the type checker's results directly rather than runtime types, to compile a function once instead of once per type combination, and to allow `match` on integers.
3. Algebraic values and `match` in native code (the `match` benchmark).
4. Real ahead-of-time output with `cranelift-object`, and an LLVM backend for `--release`.
