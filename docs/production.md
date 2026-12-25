# How far is Banang from production grade?

Honest answer: a long way. This page says what "production grade" would need and where Banang stands. The percentages are my rough judgment, not measurements, and they are meant to show the shape of the gap.

"Production grade" here means: a team could choose Banang for real work and not regret it in two years. That is a much higher bar than "the compiler works".

## Where it stands

| Area | What a production language needs | Banang today | Rough progress |
|------|---------------------------------|--------------|---------------:|
| Core language | Functions, data types, generics/traits, closures, mutable data, maps/sets, strings and Unicode, error handling (`Result`), modules and packages | Functions, lambdas and closures, algebraic types and records, tuples, maps and sets, `match`, arrays and records with assignment, strings and formatting, `Result`/`Option` with `?`, generics and traits (inferred, run-time dispatch), modules, constants, ranges and slices, Unicode symbols; no package manager, no namespaced types, no labelled `break` | 65% |
| Type system | Sound inference, good errors, generics, traits | Hindley-Milner with exhaustive `match`, typed maps/sets/records, user generics (not rigid) and traits (not checked at compile time), no per-element tuple types | 50% |
| Execution | Fast and correct on real programs; ahead-of-time builds | Interpreter, VM, native tier for numeric code (25x to 50x), JIT only, no AOT | 35% |
| Standard library | Files, I/O, time, math, strings, collections, networking, JSON | 80 builtins and a Banang-source prelude: math, text, arrays, maps, sets, parsing, `Option`/`Result`; no files, time, randomness or JSON | 20% |
| Tooling | Formatter, language server, debugger, package manager, test runner, docs generator | `check`, `fix`, `explain`, `emit`, `bench`, `build` (bundle) | 15% |
| Correctness and stability | A written specification, a large conformance test suite, fuzzing, versioning rules, backward compatibility | 127 tests plus random differential testing; no spec, no fuzzing, no stability promise | 15% |
| Platforms | Windows, macOS, Linux on x86-64 and ARM, tested in CI | Linux x86-64 only, tested | 10% |
| Safety and security | Memory safety audit, resource limits, supply-chain care | Safe Rust except a few `unsafe` blocks in the native tier, covered by tests but not audited | 20% |
| Ecosystem | Libraries, documentation for users, examples, community, bug tracker | One author, docs aimed at contributors | 2% |
| The distinctive features (effects, units, refinement types, concurrency, GPU kernels, contracts, code graph) | The reasons to choose Banang over Python, Rust or Julia | Not started (M6, M7) | 0% |

**Overall: roughly 20% of the way to production grade**, and about 40% of the way to the language as described in the plan (`checklist.md` counts 50 of 89 items, 56%, but the open items include the largest pieces of work, so effort-weighted progress is lower than the count). The two numbers differ because the plan is about features and production grade is about trust, which comes from the slowest things on the list: the standard library, the tooling, the test suite, the platforms and time in real use.

## What is realistic

- A new language reaching a trustworthy 1.0 has historically taken a team years. One author working with AI help is faster at writing code, but not at the part that builds trust: real programs exposing bugs, users asking for things, design decisions surviving contact with reality. My own guess is one to three years of steady work for a narrow 1.0, and I would not promise it.
- **A narrow target is the way to get there.** Production grade for "numeric and scientific scripts, one file to a few modules" is far more reachable than production grade for everything. A narrow target also keeps the first real users and their needs in view.
- The distinctive features are also the risky ones. Each of effects, units, refinement types and GPU kernels is research-grade work. It would be reasonable to decide which one or two are the reason Banang exists and defer the rest.

## A sensible order from here

1. Verify Windows and macOS in CI (`windows.md`).
2. Language basics that real programs need first: closures, mutable arrays, maps, modules, `Result`-style errors.
3. A real standard library: files, strings, time, math, JSON.
4. Formatter and language server; a written specification and a conformance suite built from the tests that exist.
5. Native tier extended to arrays and data, then ahead-of-time output.
6. Only then the distinctive features, starting with the one that matters most to the first real user.
