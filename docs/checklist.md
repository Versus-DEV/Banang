# Banang checklist: what is done and what is not

`[x]` done and tested. `[ ]` not done. Each line is something I checked in the code or by running it, not a plan I assume works. Items are unweighted: a one-hour item and a one-year item count the same, so read the totals at the bottom with that in mind (`production.md` has the weighted view).

## Language: values and syntax

- [x] Integers (64-bit, overflow is an error, `1_000_000` separators)
- [x] Floats (including `6.02e23`), strict `/` always gives a float, `idiv`
- [x] Booleans, strict conditions (no "truthy" values), no `null`
- [x] Strings: literals, escapes, interpolation `"x = {x}"`, `+`, comparison, `len`, looping over characters
- [x] Arrays: literals, nested, indexing, `len`, equality, `append` / `sort` / `reverse` (return new arrays)
- [x] Broadcasting: `[1, 2, 3] * 2`, array + array, elementwise `sqrt` and friends
- [x] Algebraic types and `match`, exhaustiveness checking, field access on constructors
- [x] Functions, recursion (limit 10,000), hoisted declarations, optional type annotations
- [x] `if` / `else` as statement and as value; `while`; `for ... in` arrays, strings and `range`
- [x] `break` and `continue` (v0.0.10)
- [x] Pipes `x |> f(y)`
- [x] Comments, indentation-based blocks, multi-line brackets
- [x] `assert`, `dbg`, `todo`, `input`, `print`, `write`, `eprint`
- [x] Lambdas / anonymous functions (`fn(x) x + 1`, single expression)
- [x] Closures that capture variables (by value, at creation)
- [x] Multi-statement lambdas (an indented block body, outside brackets)
- [x] Tuples (2 to 8 elements), destructuring (nested, swap, `for (a, b) in ...`), tuple patterns and annotations
- [x] Records with named fields (`type P = { x: int }`, `P { x: 1 }`)
- [x] Assigning into an array (`xs[0] = 1`, `grid[i][j] = 1`), with value semantics and in-place update when unshared
- [x] Changeable data beyond arrays: records (`p.x = 1`, any mix of fields and indexes), maps (`m[k] = v`)
- [x] Field assignment (`p.x = v`, `a.items[i].x = v`), type-checked against the declared field type
- [x] Maps and sets (sorted, `int`/`str`/`bool`/tuple keys), with checker types
- [x] String functions (`upper lower trim split join replace contains starts_with ends_with find repeat chars slice concat`)
- [x] String indexing `s[i]` and slicing syntax `xs[1:3]`, `s[:2]`, `s[2:]`
- [x] Number parsing (`parse_int`, `parse_float`; they fail with a runtime error, since there is no `Result` yet)
- [x] Number formatting (`{x:.2}`, `{n:05}`, `{s:>10}`, `{n:x}`, `{x:e}`, `{p:.1%}`)
- [x] Range syntax `0..10` and `0..=10`
- [x] Generics (`fn id<T>`, `type Pair<A, B>`) and traits (`trait`, `impl ... for`, default methods, `x.method()`)
- [x] Error handling values: `Result`, `Option`, prelude helpers, and the `?` operator
- [x] Modules and `import` (aliases, `BN_PATH`, private `_names`, cycle detection, bundled by `bn build`)
- [x] Namespaced types: two modules can declare the same type, constructor or trait name, referred to as `module.Name`
- [x] Constants (`const`, error E0112 on any later assignment, even in a function)
- [x] Unicode math symbols (`×` `÷` `≤` `≥` `≠` `∧` `∨` `¬` `√` `x²` `π` `τ` `∞`)

## Type system and checking

- [x] Hindley-Milner type inference
- [x] Exhaustive `match` checking and unreachable-arm warnings
- [x] Stable error codes (E0101 ...), `bn explain`, machine-readable `bn check --json`
- [x] `bn fix` applies safe fixes automatically
- [x] Generic functions and types written by the user (type parameters are inferred, not rigid)
- [x] Traits (dispatch by run-time type; bounds `<T: Trait>` are parsed but not checked at compile time)
- [x] Per-element tuple types in the checker (an element is `any` when the tuple's type is not yet known)
- [x] Compile-time trait-bound checking (when the argument's type is known)
- [x] Rigid generics
- [x] Units of measure checked on annotated values (no conversion; record fields are not tracked)
- [x] Contracts (`requires` / `ensures`), checked at run time on top-level functions
- [x] Refinement types as `where` conditions on parameters and returns, checked at run time (not proved statically)
- [x] Effects (`uses {}`), checked through named functions and lambdas; a function passed in as a parameter counts against whoever passes it

## Execution

- [x] Tree-walking interpreter (reference semantics)
- [x] Bytecode compiler and VM
- [x] Native code (Cranelift JIT) for numeric functions, top-level loops, read-only arrays, `print`, `break`/`continue`, math functions and lambdas over numbers
- [x] All three engines compared against each other, including error messages, on every test
- [x] `bn run`, `bn check`, `bn fix`, `bn explain`, `bn emit ir|clif|asm|ast`, `bn bench`, `bn build`, `bn doctor`
- [x] Native code for int and float arrays built with literals and `append`, and returned (only where nothing reachable prints)
- [x] Native code for assigning into an int or float array (`xs[i] = v`)
- [x] Native code for `map` / `filter` with a function or a lambda that captures nothing
- [ ] Native code for strings
- [ ] Freeing native array memory during a call (today a long loop of temporaries fills it and reruns on the VM)
- [ ] Native code for algebraic values, `match`, tuples, records, maps and `print` with format specifiers
- [ ] Ahead-of-time compilation (`bn build` is a bundle that compiles at start-up)
- [ ] Optimizing backend (LLVM) for `--release`
- [ ] Garbage collection or other memory strategy beyond Rust reference counting
- [ ] Concurrency (`spawn`, nurseries), parallel loops
- [ ] GPU kernels (`@kernel`)
- [ ] Automatic differentiation (`diff.grad`)

## Standard library

- [x] 130 builtins plus 31 prelude functions (`Option`, `Result`, `get`, `first`, ...): printing, arrays (`len sum map filter range sort reverse append slice concat contains index_of fold any all`), numbers, math, text, conversion (see `syntax.md` and `stdlib.md`)
- [x] File input and output
- [x] Time, dates (UTC), randomness
- [x] Math functions (`sin cos tan asin acos atan sinh cosh tanh exp ln log10 log2 atan2 hypot trunc sign clamp`)
- [x] Math constants (`PI`, `TAU`, `E`, `INF`, `NAN`)
- [x] More math (`gamma`, `erf`, random numbers)
- [x] Collections beyond arrays (maps, sets, heap and array helpers)
- [x] Text processing, regular expressions, JSON
- [x] Command-line arguments and environment
- [x] Processes and HTTP client (through `curl`; no sockets or servers)
- [x] Basic linear algebra on nested arrays (no BLAS, no array type)

## Tooling

- [x] Command-line tool with helpful, positioned error messages
- [x] Self-test (`bn doctor`) and continuous integration workflow written (Windows, Linux, macOS)
- [x] Code formatter (`bn fmt`)
- [x] Language server (editor support, completion, go-to-definition)
- [x] Debugger
- [x] Test runner (`bn test`, `test_*` functions)
- [x] Documentation generator
- [x] Package manager (path and git dependencies)
- [x] REPL (`bn repl`, `bn lab`)
- [ ] Installer scripts and release workflow are written, but no release has been built or run on Windows or macOS
- [ ] Hosted package registry
- [x] Markdown notebook runner (`bn notebook`)
- [x] Interactive notebook (`bn lab`, local, in the browser)

## Quality and platforms

- [x] 149 automated tests (every program that runs also has to pass the type checker), plus random program generators checked across engines
- [x] Built and tested on Linux x86-64
- [ ] Built and tested on Windows (CI written, not yet run; `bn doctor` ready)
- [ ] Built and tested on macOS and ARM
- [x] Written language specification (first draft, `spec.md`)
- [x] Fuzzing of the lexer, parser, checker and formatter (`tests/fuzz.py`, mutation-based, run by hand)
- [x] Memory-safety audit of the `unsafe` code (self-review, `audit.md`; one crash found and fixed)
- [x] Stability and versioning policy (proposed in `versioning.md`, from v0.1.0)
- [ ] Real programs written in it by someone other than its author

## The reasons Banang exists (still ahead)

- [ ] Scientific computing: units, arrays and linear algebra as first-class (M6)
- [x] AI-native tooling (M7): structured diagnostics, code graph (`bn graph`), contract checking at run time

## Totals

83 of 98 items done (**85%** by count). By count the project looks further along than by effort, because the done items are mostly small and the open ones include the largest pieces of work.
