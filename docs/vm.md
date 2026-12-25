# Banang Bytecode VM Reference (M5, part 1)

Source: `src/vm.rs`. `bn run` uses the VM by default; `bn run --interp` uses the tree-walking interpreter. `bn emit ir file.bn` prints the bytecode. `bn bench file.bn` times both engines.

## Why there are two engines

The VM was built to be a faster, simpler target than the syntax tree, and to be the stepping stone to native code. The tree-walking interpreter is kept as the **reference**: the VM must produce exactly the same output and the same error messages on every program. That is tested, not assumed (see Testing below).

## How it works

1. **Compile.** Each function becomes a list of instructions (`Op`), with a constant pool, a table of name references, and tables for `match` arms and `for` loops. The top-level code becomes a function called `<main>`.
2. **Locals become slots.** A function's parameters and every name it assigns (including loop variables and pattern variables) get a numbered slot at compile time, so variable access is an array index, not a name lookup. Top-level variables get global slots.
3. **Stack machine.** Instructions push and pop a value stack. Calls push a frame; locals live in one shared array.
4. **No Rust recursion for Banang calls.** Calling a Banang function does not recurse in the VM, so deep recursion does not use the Rust stack. The 10,000-call limit is kept so behavior matches the interpreter. (`map`/`filter` calling back into a Banang function do recurse once per nesting level.)

Example (`bn emit ir`), for `fib`:

```
fn fib  params=1 locals=1
  0000  LoadLocal(0)
  0001  PushInt(2)
  0002  Bin(Lt)
  0003  JumpIfFalse(6)
  0004  LoadLocal(0)
  0005  Return
  0006  LoadLocal(0)
  0007  PushInt(1)
  0008  Bin(Sub)
  0009  CallFn(0, 1)           ; fib(1 args)
  ...
```

## Instruction set

| Group | Instructions |
|-------|--------------|
| Values | `PushInt PushBool PushUnit Const Pop MakeList Concat` |
| Variables | `LoadLocal LoadLocalChk LoadGlobal LoadRef StoreLocal StoreLoc` |
| Operators | `Neg Not CheckBool Bin BinImm` (`BinImm` is an operator with a literal integer on the right, such as `x + 1`) |
| Control | `Jump JumpIfFalse AndJump OrJump Return Fail` |
| Calls | `Call CallPipe CallFn CallBuiltin` |
| Data | `Index Field` |
| Loops | `IterInit ForNext` |
| Match | `TestPat RestoreArm NoMatch` |

Details worth knowing:

- **Names that may be unset.** A local that is not a parameter can be read before it is assigned (the interpreter then falls back to a global or function of that name). `LoadLocalChk` and `LoadGlobal` keep that behavior: if the slot is empty, they resolve the name the same way the interpreter does.
- **Direct calls.** A call to a known function or builtin by name compiles to `CallFn` or `CallBuiltin`, which skip the generic lookup. This is only done when no variable of that name could shadow it.
- **Pattern variables** are written into their slots when an arm matches and restored by `RestoreArm` afterwards, which is how they stay scoped to the arm.
- **Fast paths.** Integer and float arithmetic and comparison, and the common builtins (`len`, `idiv`, `abs`, `min`, `max`, `sqrt`), are handled inline. Anything unusual falls back to the shared code in `interp.rs`, so errors are identical.

## Shared code

The VM and the interpreter share the same arithmetic (`arith`, `binary`), builtins (`builtin`, through a small `Host` interface for output and for calling back into user functions) and values. Arrays and algebraic values are reference-counted, so passing and reading them never copies them.

## Testing

`cargo test` includes differential tests that run a program on **both** engines and require the same output and the same error message:

- 47 handwritten programs (all builtins, patterns, scoping, error cases, shadowing, deep recursion and the recursion limit)
- all example programs
- 400 randomly generated expressions (arithmetic, comparisons, logic, indexing, builtins, pipes; many of them errors on purpose)
- 150 randomly generated programs with types, functions, loops and `match`
- fast-path edge cases (division by zero, overflow, `i64::MIN`, mixed int and float)

Differences in error *positions* are not compared (only messages). One known difference: a top-level `return` inside a nested block reports the position of the `return`, where the interpreter reports the position of the whole top-level statement.

## Performance (measured, honest)

Release build, best of 7 runs, on a shared 2.1 GHz cloud CPU, output captured. Absolute numbers will differ on your machine; the ratios are what matter. Run `bn bench examples/bench/NAME.bn` to reproduce.

| Benchmark | Interpreter | VM | Speedup |
|-----------|-------------|----|---------|
| `fib` (fib(27), call-heavy) | 190 ms | 78 ms | 2.4x |
| `loops` (2M iterations, top-level variables) | 519 ms | 330 ms | 1.6x |
| `collatz` (nested loops, builtin calls) | 1119 ms | 604 ms | 1.9x |
| `arrays` (`map`, `filter`, broadcasting over 300k items) | 185 ms | 149 ms | 1.2x |
| `match` (3000 inserts into a binary tree) | 57 ms | 19 ms | 3.0x |

The VM is **1.2x to 3x** faster, which is modest. It runs about 12 ns per instruction here, more than a tuned VM would. Things I tried that did not help measurably: restructuring the dispatch loop, and building with `panic = "abort"`. The array benchmark is dominated by shared builtin code, so the VM cannot speed it up much.

The biggest single improvement in this milestone was not the VM at all: algebraic values were being deep-copied every time a variable was read. The `match` benchmark took **14.6 seconds** before that was fixed, and about 0.06 s after (both engines).

Real speed comes from the native tier (`native.md`), which compiles numeric functions and top-level loops to machine code with unboxed values. The VM calls into it at two places: a user function call whose arguments are all `int`, `float` or `bool` (`try_native`), and a new `NativeLoop` instruction emitted before each top-level `while` or `for ... in range(...)` (`try_region`). If the native tier declines, execution continues with the ordinary bytecode that follows, so the VM stays complete on its own.

## Known limitations

- Values are boxed (32 bytes each) and reference-counted; there is no unboxed fast path yet
- Strings are copied on read (only arrays and algebraic values are shared)
- A `match` or `if` block cannot appear inside parentheses, because line layout is switched off there (this is a language limitation, not a VM one)
- No optimizer: no constant folding, no dead-code removal, no jump threading
