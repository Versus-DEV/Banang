# Banang Type Checker Reference (M3)

Source: `src/types.rs`. Run with `bn check file.bn`. `bn run` also runs the checker first and refuses to run a program that fails it (`--no-check` skips this).

The checker finds mistakes before the program runs and reports **all** of them at once, each with a stable code, a location and, where possible, a hint.

## What it does

- **Hindley-Milner inference.** You don't have to write types. Types are inferred by unification, and top-level functions are generalized, so one function can be used at several types:

```
fn id(x)
    x                  # id: (a) -> a
print(id(1), id("a"))  # fine
```

- **Mutual recursion** is handled by checking groups of functions that call each other together (strongly connected components), dependencies first.
- **Exhaustive `match`.** A `match` that misses a case is an error, and the message shows a case that is not covered, including nested patterns: ``non-exhaustive match: `Some(None)` is not covered``.
- **Constructors, fields, arity, names** are all checked, with "did you mean" hints for typos.

Print inferred types with `bn check --types file.bn`:

```
fn insert: (Tree, int) -> Tree
fn square: (a) -> a where a: number or array
fn fizzbuzz: (a) -> str where a: number
```

## The numeric rules

Banang's arithmetic works on ints, floats and arrays of them, so inferred types carry a small constraint after `where`:

| Constraint | Meaning |
|------------|---------|
| `a: number` | a scalar `int` or `float` (this is what an integer literal like `2` is) |
| `a: number or array` | a number, or an array of numbers (broadcasting) |
| `a: number or str` | something `+` accepts: a number or a string |

So `fn square(x) x * x` accepts `3`, `2.5` and `[1, 2, 3]`, and rejects `"a"`.

- An `int` may be used where a `float` is expected (parameters, returns, annotated `let`, reassignment). The reverse is an error.
- `/` always produces a float, so dividing two unknown numbers gives the type `any`.
- Comparison operators don't work on arrays; `==` does.
- Integer literals are flexible: `[10, 20]` multiplied by `1.5` stays `array[int]` for checking, and the product is `array[float]`.

## Rules worth knowing

- **Conditions are `bool`.** ``if 1`` is an error with the hint ``write an explicit comparison, for example `x != 0` ``.
- **One type per variable.** `x = 1` followed by `x = "a"` is an error. `x = 0` followed by `x = x + 1.5` is fine (the literal adapts).
- **Top-level order.** Using a top-level variable before its first assignment is an error (E0110). Inside functions, globals can be read freely.
- **`if` and `match` as values** must have branches of the same type. Used as statements, branches may differ.
- **Pattern variables** exist only inside their own arm, in both the checker and the interpreter. A pattern variable with the same name as an outer variable shadows it inside the arm and the outer value is back afterwards.
- **Unannotated constructor fields have type `any`**, which unifies with everything and disables checking for that field. Write `Circle(r: float)` to get full checking.
- **`any`** also comes from `: any` annotations and from builtins whose result depends on the argument shape.
- **Builtins** such as `print`, `len`, `range`, `min`, `max`, `sqrt`, `pow` have their own call rules (variadic, array-aware). Passing a builtin as a value (for example `map(xs, abs)`) uses a simpler signature.
- **Types written as annotations:** `int float str bool unit any array[T]` and declared type names. Units like `float<m>` are parsed and ignored until M6.

## Diagnostic codes

| Code | Meaning |
|------|---------|
| E0001 | Lexer error (see `lexer.md`) |
| E0002 | Syntax error (see `parser.md`) |
| E0101 | Type mismatch (arguments, returns, assignments, patterns, annotations) |
| E0102 | Undefined name (with a "did you mean" hint) |
| E0103 | Wrong number of arguments |
| E0104 | `if` or `match` branches have different types |
| E0105 | Unknown type name in an annotation |
| E0106 | Bad operand: operator, condition or comparison |
| E0107 | `return` outside a function |
| E0108 | Unknown field, or a field not present in every variant |
| E0109 | Cannot call, index or loop over that type |
| E0110 | Name used before it is assigned |
| E0201 | Non-exhaustive `match` |
| E0202 | Unknown constructor in a pattern |
| E0203 | Constructor pattern has the wrong number of fields |
| E0204 | Or-pattern alternatives bind different names |
| E0301 | Duplicate type, constructor or function |
| W0201 | Warning: unreachable `match` arm (an earlier arm already covers it) |
| R0001 | Runtime error (reported by `bn run`) |

## Machine-readable output

`bn check --json file.bn` prints one JSON object and exits 1 if there are errors (the full format, including `severity` and `fixes`, is in `cli.md`):

```
{"ok":false,"errors":[{"code":"E0201","message":"non-exhaustive match: `Point` is not covered",
 "file":"a.bn","line":4,"col":5,"help":"add an arm like `Point => ...`, or a catch-all `_ => ...`"}]}
```

Syntax errors use the same shape (codes E0001/E0002). `help` is human-readable text; machine-readable edits are in the `fixes` list.

## Warnings, fixes and `todo`

- **W0201 unreachable arm** is a warning: it is shown but does not stop `bn run`. Detection uses the same pattern-matrix algorithm as exhaustiveness (is there any value this arm matches that earlier arms do not?).
- **Fixes** come in three kinds: replace a name (typos: E0102, E0105, E0202), add a missing `match` arm (E0201), and delete an unreachable arm (W0201). Only deleting an unreachable arm is `machine_applicable`; the others need confirmation. `bn fix` and `bn fix --all` apply them.
- **`todo(msg)`** is a builtin that stops the program with `not yet implemented: msg`. For the checker its result has type `any`-like (it fits any branch), so a program with `todo` placeholders type-checks. `bn fix --all` inserts `Name => todo("Name")` for missing arms; the program then runs but fails if that arm is ever reached, which is the point: it cannot silently pass.

## How exhaustiveness is checked

Each arm becomes a row of patterns (or-patterns are expanded into several rows). The checker then asks, column by column, whether some value is matched by no row. If every constructor of the type appears in the column, it checks each constructor's fields recursively; otherwise the wildcard rows decide. The first uncovered shape found is printed. Literals (numbers, strings) are an infinite domain, so they always need a catch-all arm; `true` and `false` together are exhaustive.

## Known limitations

- Unreachable-arm detection looks at whole arms only; an unreachable alternative inside an or-pattern (`A | B` where `B` is already covered) is not reported unless every alternative is
- No units-of-measure checking (M6), no effects (`uses`), no contracts
- Only top-level functions are generalized; variables are monomorphic
- Assigning a different type to a loop variable you reused is an error (`for x in ints` then `for x in strs`)
- Dividing two values of unknown numeric type gives `any`
- `sqrt`, `floor` etc. on an argument of unknown shape give `any`
- Hints are text, not structured edits
- A checker error can be a false positive; `bn run --no-check` bypasses it, and such cases are worth reporting as bugs

## Tests

`cargo test` runs the checker tests in `src/types.rs`: all examples check clean, the broken examples give exactly their expected codes, inference of numeric and polymorphic functions, mutual recursion, bool conditions, operand errors, "did you mean" hints, argument errors, exhaustiveness (missing arms, nested, literals, booleans, or-patterns), pattern errors, branch types, reassignment rules, return types, use-before-assignment, globals, pipelines, indexing and loops, fields and constructors, annotations, duplicates, interpolation, math builtins, multiple errors at once, and regression tests for two false positives found during development.
