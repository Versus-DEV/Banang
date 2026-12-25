# Banang language specification (first draft, v0.0.16)

This describes what the v0.0.16 implementation does. Where this text and the implementation differ, that is a bug in one of them. `syntax.md` has examples and the full builtin list.

## 1. Lexical structure

- Source is UTF-8. `#` starts a comment that runs to the end of the line.
- Blocks are formed by indentation with spaces; tabs are rejected. Line breaks inside `()`, `[]` and `{}` are ignored. A line starting with `|>` continues the previous line.
- Keywords: `fn let if else match return for in while break continue type true false and or not`. `import`, `trait`, `impl`, `const`, `requires`, `ensures`, `uses` and `where` are words with meaning only in their positions.
- Integers are 64-bit signed and may contain `_`. Floats have a decimal part or an exponent. Strings use `"..."` with escapes and `{expression}` interpolation.
- `π` and `τ` are read as `PI` and `TAU`.

## 2. Operators, loosest first

| Level | Operators |
|---|---|
| 1 | `\|>` |
| 2 | `or` |
| 3 | `and` |
| 4 | `not` (prefix) |
| 5 | `==` `!=` `<` `<=` `>` `>=` |
| 6 | `+` `-` |
| 7 | `*` `/` `%` |
| 8 | `-` (prefix) |

Binary operators associate to the left. `/` always gives a float. Integer overflow and division by zero are runtime errors. `and` and `or` short-circuit. Conditions must be `bool`.

## 3. Declarations

- `fn name<T: Trait>(p: type where cond) -> type where cond uses {Effects}`, then an indented body. Every annotation is optional. The value of the last expression is returned.
- `requires` and `ensures` lines come first in a top-level function body.
- `type Name = A(x: int) | B` declares an algebraic type; `type Name = { x: int }` declares a record.
- `trait` declares methods, with optional defaults; `impl Trait for Type` provides them.
- `const NAME = value` cannot be assigned again. `let name: type = value` annotates a variable.
- Each variable has one type.

## 4. Types

`int`, `float`, `str`, `bool`, `array[T]`, `map[K, V]`, `set[T]`, tuples `(A, B)` of 2 to 8 elements, function types, declared types, and type parameters. Types are inferred. There is no `null`. An `int` is accepted where a `float` is expected.

Inside a generic function a type parameter is rigid: it matches only itself. Type annotations may carry a unit, such as `float<m/s>`. Everything after the first `/` is the denominator. Units are checked, not converted; a plain number adopts the unit it meets; record fields and builtin results other than a few numeric ones are not tracked.

## 5. Values and evaluation

Arrays, records, maps and sets have value semantics: assigning or passing one never lets another name see later changes. Lambdas capture variables by value when created. Arguments are evaluated left to right. Recursion is limited to 10,000 calls.

`match` must be exhaustive. `?` returns early from a function with the failure value of a `Result` or `Option`.

`where` conditions, `requires`, `ensures` and `assert` are checked at run time. `uses` is checked by `bn check`.

## 6. Modules

`import name` or `import "path.bn" as alias`. Members are read with `alias.member`. Names starting with `_` are private. A module's top-level statements run once. Imports may not form a cycle. If two files declare the same type, constructor or trait name, refer to it as `alias.Name`; the unqualified name is an error in any file that does not declare it.
