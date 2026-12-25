# Banang Interpreter Reference (M2)

Source: `src/interp.rs`. Run with `bn run --interp file.bn`. It is a tree-walking interpreter: it evaluates the syntax tree directly, with no compilation step. Since v0.0.6 it is the **reference implementation**: `bn run` uses the faster bytecode VM (see `vm.md`), and the VM is tested to behave exactly like this interpreter. The two share the same arithmetic, builtins and values.

## Structure

- `Value`: `Int(i64)`, `Float(f64)`, `Str`, `Bool`, `Unit`, `List`, `Ctor { name, fields }` (algebraic values), plus callable values `Func`, `Builtin`, `CtorFn`
- `Interp`: a stack of variable frames (frame 0 is global), a table of user functions, a table of constructors, a call-depth counter
- `run` does two passes: first it registers every `type` and `fn` (hoisting), then it executes the remaining top-level statements in order
- Control flow uses `Result<Value, Signal>` where `Signal` is `Return(value)` or `Fail(error)`. `return` is an early exit caught by the nearest function call

## Evaluation notes

- `a |> f(x)` evaluates `a` first, then calls `f(a, x)`. `a |> f` calls `f(a)`. The pipe is evaluated directly from the `Pipe` node.
- `and` / `or` short-circuit and require bool operands.
- `match` tries arms top to bottom. A successful arm binds its pattern variables in the current frame, runs its block, then restores the previous values (or removes the names), so pattern variables never outlive their arm. Or-patterns try each alternative in order.
- Constructors with fields are callable values (`Circle(2.0)`); field-less constructors are plain values (`Point`). Arity is checked at the call.
- The last statement of a block is its value, which is how functions and `if`/`match` produce results.
- `bn run` executes on a thread with a 256 MB stack so the 10,000-call recursion limit is reached before the real stack runs out.

## Errors

Runtime errors carry a line and column and print with a caret. Messages seen so far: `undefined name 'x'`, `index N out of range for array of length M`, `expected bool, found T`, `cannot apply '+' to int and str`, `cannot combine arrays of length A and B`, `modulo by zero`, `integer overflow`, `no match arm matched V`, `F expects N argument(s), got M`, `recursion limit exceeded`, `'return' outside of a function`, `function 'f' is defined twice`.

## Known limitations

- **Performance:** arrays are shared by reference, so reading a variable or indexing no longer copies. Measured in a release build: 20,000 index reads on a 20,000-item array take about 0.006 s (this was 2.0 s before arrays were shared), a 200,000-iteration `while` loop with `len` and indexing takes about 0.08 s, and `fib(25)` takes about 0.07 s. `append`, `sort` and `reverse` still build a new array.
- Type annotations are ignored at runtime.
- Algebraic values (`Circle(2.0)`) are shared by reference like arrays. Before v0.0.6 they were deep-copied whenever a variable was read, which made building a 3,000-node tree take 14.6 s instead of 0.06 s.
- No closures or lambdas, no `a[i] = x`, no `input` error handling beyond returning an empty string at end of input.
- `range` builds the whole array and refuses more than 10,000,000 items.
- The error location for a binary expression is the start of its left operand.

## Tests

`cargo test` runs 21 interpreter tests (including string interpolation, pattern-variable scope and `todo`): print formats, arithmetic, broadcasting, pipes with `map`/`filter`/`sum`, vertical pipelines, recursion and the recursion limit, algebraic types with `match` (literals, or-patterns, nested patterns, block arms), field access, loops and `if` as a value, short-circuiting and strict bools, hoisting, scope rules, math builtins, and error messages.
