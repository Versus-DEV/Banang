# Banang Syntax Guide (v0.1 subset)

Everything in this guide runs today with `bn run`, unless a section says **planned**. Programs are type-checked first (see `types.md`).

## Basics

```
# a comment runs to end of line
name = "banang"        # bind a value; no keyword needed
let limit: int = 10    # `let` with an optional type annotation
```

- Blocks are made by indentation (spaces only, no tabs). No braces, no semicolons.
- One statement per line. A line ending inside `( )` or `[ ]` continues on the next line.
- Types are optional. When written they follow a colon: `x: int`.

## Values

| Kind | Examples |
|------|----------|
| Integer | `42`, `1_000_000` |
| Float | `3.14`, `0.5`, `6.02e23`, `1e-9` |
| String | `"hello\n"` (escapes: `\n \t \" \\`) |
| Boolean | `true`, `false` |
| Array | `[1, 2, 3]`, `[]` |

There is no `null` or `nil`, by design.

## Printing and output

| Function | Behavior |
|----------|----------|
| `print(a, b, ...)` | Write the arguments separated by one space, then a newline. `print()` writes a blank line |
| `write(x)` | Write one value with no newline |
| `eprint(a, ...)` | Like `print`, to standard error |
| `input(prompt)` | Show the prompt, read a line from standard input, return it as a `str` |
| `dbg(x)` | Write `[line:col] value` to standard error and return `x` |
| `assert(cond, msg)` | Stop with an error if `cond` is false; `msg` is optional |
| `todo(msg)` | Stop with `not yet implemented: msg`. Fits anywhere a value is expected, so it is a safe placeholder while writing code |

Strings print as plain text; inside arrays they print quoted: `print("hi", ["hi"])` shows `hi ["hi"]`. Floats always show a decimal point (`2.0`). Algebraic values print like their constructor: `Circle(2.0)`, `Point`.

`str(x)` and `+` also work: `"total: " + str(total)`.

**String interpolation:** `"x is {x}, double {x * 2}"` puts the value of any expression into the string. Write `\{` and `\}` for literal braces. An interpolation must fit on one line, and a bare `}` in a string is an error.

**Open design question:** in the finished language every function declares its side effects (`uses { Fs, Net, Gpu }`), so `print` will need an `Io` effect. The plan is that top-level scripts get it implicitly, library code must write `uses { Io }`, and pure functions (`uses {}`) can never print, with `dbg` as the one exception. Not decided yet.

## Operators

From loosest to tightest binding:

| Level | Operators |
|-------|-----------|
| 1 | `\|>` (pipe, left-associative) |
| 2 | `or` |
| 3 | `and` |
| 4 | `not` (prefix) |
| 5 | `==  !=  <  <=  >  >=` |
| 6 | `+  -` |
| 7 | `*  /  %` |
| 8 | `-` (prefix negation) |
| 9 | call `f(x)`, index `a[i]`, field `a.b` |

So `prices * 1.18 |> sum` means `sum(prices * 1.18)`. Because pipe binds loosest, whole arithmetic expressions can feed a pipeline without parentheses. Arithmetic on arrays broadcasts elementwise (see Semantics).

## Functions

```
fn double(n: int) -> int
    n * 2

fn fib(n: int) -> int
    if n < 2
        return n
    fib(n - 1) + fib(n - 2)
```

- Parameter and return types are optional.
- The last expression in a body is its value; `return` exits early.
- Functions are declared at the top level only (no nested `fn` declaration). For small anonymous functions use a lambda.

## Lambdas and closures

```
double = fn(x) x * 2
print(double(4), map([1, 2, 3], fn(x) x + 1))

fn adder(n)
    fn(x) x + n          # a closure: remembers n

add5 = adder(5)
print(add5(10))          # 15
print([1, 2, 3, 4] |> filter(fn(x) x % 2 == 0) |> map(fn(x) x * x))
```

- `fn(params) expression` is a function value. The body is one expression, so for several statements write a named function.
- A lambda **captures by value**, at the moment it is created: it keeps a copy of the variables it uses from the enclosing function (or from the top level). Later changes to those variables do not affect it, and a lambda can never change them. This keeps closures simple and safe, and it matches arrays being values.
- A lambda that uses no outside variables is just a function reference. Printing shows `<fn lambda_1>` or `<closure lambda_1>`.
- Lambdas are fully type-checked, including the types of what they capture.
- A lambda's body can be one expression (`fn(x) x + 1`) or an indented block of statements when it is not inside brackets:
  ```
  f = fn(x)
      y = x * 2
      if y > 5
          return y
      y + 100
  ```
  Inside the parentheses of a call only the one-expression form works (see the layout rules); put a longer body in a named function or assign it to a name first.
- Internally each lambda becomes a hidden function named `__lambda_N`, which can show up in error messages.

## Conditionals

`if` is an expression, so it can produce a value.

```
biggest = if x > y
    x
else if x == y
    y
else
    0
```

Conditionals are block-only: the body goes on indented lines (no one-line `if`). There is no `elif`; write `else if`.

## Loops

```
i = 0
while i < 3
    print(i)
    i = i + 1

for v in xs
    print("v =", v)
```

Use `range` to count: `for i in range(5)` runs 0 to 4, `range(1, 4)` gives 1, 2, 3, and `range(10, 0, -4)` gives 10, 6, 2. There is no `0..10` syntax. You can also loop over a `str` (one character at a time).

`break` leaves the nearest enclosing loop and `continue` skips to its next iteration:

```
for x in [1, 2, 3, 4, 5, 6]
    if x == 2
        continue
    if x == 5
        break
    print(x)
```

This prints 1, 3, 4. Both apply to the innermost loop only, and both are an error (E0111) outside a loop, including in a function body that is called from inside a loop.

## Algebraic types and `match`

```
type Shape = Circle(r: float) | Square(s: float) | Point

fn area(s: Shape) -> float
    match s
        Circle(r) => 3.14159 * r * r
        Square(side) => side * side
        Point => 0.0
```

Pattern rules:

| Pattern | Meaning |
|---------|---------|
| `_` | matches anything, binds nothing |
| `n` (lowercase) | matches anything, binds it to `n` |
| `Circle(r)` | constructor; capitalized names are constructors |
| `Point` | constructor with no fields |
| `0`, `"zero"`, `true`, `-1` | literal |
| `1 \| 2 \| 3` | any of several patterns |

An arm body is either an expression on the same line after `=>`, or an indented block on the following lines. Exhaustiveness checking (the compiler refusing to build when a case is missing) is milestone M3. Until then a `match` with no matching arm stops at runtime with "no match arm matched ...".

## Pipes

```
total = xs |> map(double) |> sum

report = xs
    |> map(double)
    |> sum
```

`a |> f(x)` means `f(a, x)`: the left side becomes the first argument. A line that starts with `|>` continues the previous line, so long pipelines can be written vertically.

## Types and units

```
fn speed(d: float<m>, t: float<s>) -> float<m/s>
    d / t
```

Type forms: `int`, `float`, `Shape`, `array[int]`, `float<m/s>`. The parser accepts and records these. Types are checked and inferred (see `types.md`). Unit tags like `<m/s>` are parsed but not checked until M6, and the interpreter ignores all annotations.

## Builtin functions

| Group | Functions |
|-------|-----------|
| Output and debugging | `print write eprint input dbg assert todo` |
| Arrays | `len sum map filter range sort reverse append min max` |
| More on arrays | `slice(xs, a, b)` `concat(a, b)` `contains(xs, x)` `index_of(xs, x)` `fold(xs, init, f)` `any(xs, f)` `all(xs, f)` |
| Numbers | `abs sqrt pow floor ceil round trunc sign clamp(x, lo, hi) idiv min max` |
| Math | `sin cos tan asin acos atan sinh cosh tanh exp ln log10 log2` (one number), `atan2(y, x)` `hypot(a, b)` |
| Text | `upper lower trim` `split(s, sep)` `join(xs, sep)` `replace(s, from, to)` `contains(s, sub)` `starts_with` `ends_with` `find(s, sub)` `repeat(s, n)` `chars(s)` `slice(s, a, b)` `concat(a, b)` |
| Conversion | `str int float parse_int parse_float` |
| Maps and sets | `has keys values items put get_or merge remove set add union intersect difference to_list` (see Maps and sets) |
| Other | `panic(message)` ends the program with an error |

- `abs sqrt floor ceil round trunc sign` and the math functions also work elementwise on arrays. Arrays are values: `append`, `sort`, `reverse`, `slice` and `concat` return a new array and leave the original alone.
- Domain errors are runtime errors, like `sqrt` of a negative: `ln(0)` (`ln of a non-positive number`), `asin(2)`. `trunc` and `sign` return an `int`; `clamp` returns an `int` if all three arguments are `int`, otherwise a `float`.
- Strings are counted in characters, not bytes: `len("héllo")` is 5, `find` returns a character position or -1, `slice("héllo", 1, 4)` is `"éll"`. `slice(x, a)` goes to the end. A `slice` outside the array is an error, not a clamp.
- `parse_int` and `parse_float` are runtime errors on bad input, because the language has no `Result` type yet (`parse_int("abc")` gives `cannot parse "abc" as an int`).
- There are no constants like `pi` yet; use `atan2(0, -1)` (or `4 * atan(1)`).

## Ranges, slices and string indexing

```
for i in 0..5            # 0, 1, 2, 3, 4   (same as range(0, 5))
    print(i)
for j in 1..=3           # 1, 2, 3         (inclusive end)
    print(j)
xs = [10, 20, 30, 40, 50]
print(xs[1:3], xs[:2], xs[3:], xs[:])     # [20, 30] [10, 20] [40, 50] [10, 20, 30, 40, 50]
s = "héllo"
print(s[1], s[1:4])                        # é éll
```

- `a..b` and `a..=b` build the same array `range` does, and bind more loosely than arithmetic: `0..n - 1` means `0..(n - 1)`.
- `xs[a:b]` is `slice(xs, a, b)`: positions outside the array are an error, never clamped. Either side may be left out. It works on arrays and strings.
- `s[i]` is a one-character `str`. Indexes are in characters, not bytes, and a bad index is an error.

## Tuples and destructuring

```
t = (1, "a", 2.5)
print(t, t.0, t.1)                 # (1, "a", 2.5) 1 a
fn divmod(a, b)
    (idiv(a, b), a % b)
q, r = divmod(17, 5)               # destructure: q = 3, r = 2
a, b = b, a                        # swap
((p, q), z) = ((1, 2), 3)          # nested; use _ to ignore a part
for (k, v) in items(m)             # in a for loop
    print(k, v)
match t
    (0, y) => y                    # tuple patterns
    (x, y) => x + y
```

- A tuple has 2 to 8 elements (`(7,)` is a one-element tuple). Elements are read with `.0`, `.1`, and so on. Tuples compare by value.
- **The checker does not track the types of individual tuple elements**; an element's type is only known at run time. (Annotations such as `p: (int, int)` are accepted.)
- Destructuring a value of the wrong size is a run-time error.

## Records, field assignment and generics

```
type Point = { x: float, y: float }      # a type with one constructor and named fields
p = Point { y: 2.5, x: 1.0 }             # fields in any order; { x, y } is shorthand for { x: x, y: y }
p.x = 9.0                                # replaces one field
b.items[2].label = "z"                   # any mix of fields and indexes
```

- Records are values: `q = p` followed by `p.x = 9.0` leaves `q` unchanged. Assigning a field builds a new record, so it is not meant for huge records in hot loops.
- A field's declared type is checked on assignment. A missing, extra or repeated field in `Point { ... }` is an error.
- **Generics:** type parameters go in angle brackets, `fn id<T>(x: T) -> T` and `type Pair<A, B> = { first: A, second: B }`. Each parameter is a fresh type variable that ties the annotated types together (`same(1, "x")` is rejected for `fn same<T>(a: T, b: T)`). Parameters are inferred, not rigid, and a bound such as `<T: Show>` is accepted and checked only at run time through the trait's dispatch.
- To write a generic type in an annotation, use square brackets: `map[str, int]`, `array[T]`, `set[int]`.

## Maps and sets

```
m = {"b": 2, "a": 1}                 # a map; {} is an empty map
m["c"] = 3                           # insert or replace; m["a"] reads (a missing key is an error)
print(len(m), has(m, "a"), keys(m), values(m), get_or(m, "z", 0))
for k in m                           # loops over keys, in sorted order
    print(k, m[k])
for (k, v) in items(m)               # (key, value) tuples
    print(k, v)
s = {3, 1, 2}                        # a set; set([1, 2]) builds one from an array
print(has(s, 2), add(s, 9), union(s, {7}), intersect(s, {1}), difference(s, {1}), to_list(s))
```

- Keys (and set elements) can be `int`, `str`, `bool`, or tuples of those. Floats and arrays cannot be keys.
- Maps and sets are values, like arrays: `b = a` then changing `a` leaves `b` alone. `put(m, k, v)`, `remove(m, k)`, `merge(a, b)` and `add(s, x)` return new ones. An unshared map is updated in place.
- **Iteration is in sorted key order, not insertion order.** This keeps output deterministic.
- A function that takes a map and indexes it with a parameter should annotate it (`m: map[str, int]`): without a hint the checker assumes `m[k]` is an array when `k` could be an `int`. A string, bool or tuple key is understood to mean a map.
- `map_get(m, k)` returns an `Option` (below).

## Number formatting

Inside an interpolated string, `{expr:spec}` formats the value:

```
x = 3.14159
n = 42
print("{x:.2}")            # 3.14
print("{x:8.3f}|{n:5}|{n:<5}|{n:^7}|{n:*>7}|")
print("{n:05} {n:+d} {n:x} {n:b} {x:e} {0.256:.1%}")
```

The spec is `[fill][<|>|^][+][0][width][.precision][type]`. Types: `d` (int), `f` (fixed decimals, default 6), `e` (scientific), `x X o b` (radix, ints), `%` (multiply by 100), `s` (as text). Numbers align right by default, text left. A mismatch (`{x:d}` on a float, a precision on an int) is a run-time error.

## Constants

```
const LIMIT = 100
const NAMES = ["a", "b"]
```

A `const` is set once, at the top level, and any later assignment to that name, anywhere (even inside a function, where it would otherwise make a local), is error E0112. A constant's value can be any expression, evaluated when the program starts. The standard constants `PI`, `TAU`, `E`, `INF` and `NAN` are always available (and also as `π`, `τ`, `∞`).

## Result, Option and `?`

```
fn parse_sum(a, b)
    x = try_parse_int(a)?          # on Err, returns that Err from parse_sum
    y = try_parse_int(b)?
    Ok(x + y)

match parse_sum("1", "z")
    Ok(n) => print("sum", n)
    Err(e) => print("failed:", e)
```

- `Option` is `Some(value) | None`; `Result` is `Ok(value) | Err(error)`. They are ordinary types defined in the **prelude**, a built-in Banang source that is merged into your program only when you use a name from it. If you define a function or type with the same name, yours is used instead.
- Prelude functions: `unwrap unwrap_or is_ok is_err map_ok and_then to_option` (Result); `unwrap_opt opt_or is_some is_none map_some ok_or` (Option); `get(xs, i) first last find_first map_get` (return an Option); `try_parse_int try_parse_float` (return a Result). Errors raised by `panic(message)` or by `unwrap` of an `Err` end the program.
- `e?` works on both types and only inside a function. It is evaluated *before the rest of its statement* (so `a and f()?` always runs `f()`), and it cannot appear in the condition of a `while`.

## Traits and methods

```
type Shape = Circle(r: float) | Rect(w: float, h: float)

trait Describe
    fn area(self) -> float            # required
    fn describe(self)                 # has a body: a default
        "area {area(self)}"

impl Describe for Shape               # an ADT type, a constructor, or int/float/str/bool/array/map/set
    fn area(self) -> float
        match self
            Circle(r) => 3.14 * r * r
            Rect(w, h) => w * h

print(Circle(1.0).describe(), Rect(2.0, 3.0).area())
```

- `x.m(args)` is the same as `m(x, args)`: it calls the function or builtin `m`, so `"a,b".split(",").len()` works. If `m` is also the name of a record field the field wins, except that a trait method always wins over a field of the same name.
- A method name works like an ordinary function name, so `area(shape)` is fine too. Dispatch is **by the run-time type of the first argument** (`self`); calling a method on a value with no implementation is a run-time error (`no implementation of 'area' for int`).
- `impl Type` without a trait defines methods directly. An `impl` that leaves out a method with no default is an error, as is a method the trait does not declare. A method name cannot clash with a function, and two traits cannot declare the same method name.
- Generic bounds like `<T: Show>` are accepted; they are not checked at compile time.

## Modules

```
# mathx.bn
const SCALE = 10
fn scale(n)
    n * SCALE
fn _helper(n)                 # a leading underscore means private
    n + 1

# app.bn
import mathx                  # or: import mathx as m     or: import "lib/util.bn" as u
print(mathx.scale(3), mathx.SCALE)
```

- `import name` looks for `name.bn` next to the importing file, then in its `modules/` folder, then next to the main program, then in the folders listed in the `BN_PATH` environment variable. `import "path.bn"` is relative to the importing file.
- A module's top-level statements run once, when it is first imported, before the importer's code. Importing the same file twice (even under two names) loads it once.
- Functions, variables and constants are reached as `alias.name`. Everything is exported except names starting with `_`. Module names are **read-only** from outside: `mathx.SCALE = 5` is an error. Functions in a module still cannot change the module's variables (assignments in functions make locals), exactly like the main program.
- **Types, constructors, traits and methods are global**, not namespaced: `mathx.Point` and `Point` are the same, and two modules defining a `Point` type clash.
- A circular import is an error that prints the chain. Errors inside a module are reported against that module's file and line.
- `bn build` embeds every imported module in the executable.

## Unicode symbols

`×` `÷` `−` `≤` `≥` `≠` `∧` `∨` `¬` `→` `⇒` `√x` (square root), `x²` and `x³` (powers), `π` `τ` `∞` are accepted as the plain operators and constants (`*` `/` `-` `<=` `>=` `!=` `and` `or` `not` `->` `=>` `sqrt(x)` `pow(x, 2)` `PI` `TAU` `INF`).

## Semantics

- **Division:** `/` always gives a float (`7 / 2` is `3.5`). Use `idiv(7, 2)` for integer division (`3`). `%` is the remainder and takes the sign of the left side.
- **Overflow:** integer arithmetic that overflows 64 bits is an error, never a silent wraparound.
- **Conditions are strict:** `if`, `while`, `and`, `or`, `not` need a `bool`. `if 1` is an error; there is no "truthy".
- **Broadcasting:** `+ - * / %` work between arrays and numbers (`[1, 2, 3] * 2`) and between two arrays of the same length. A length mismatch is an error. Comparison operators do not broadcast.
- **Equality:** `==` compares structurally (arrays, algebraic values) and treats `1 == 1.0` as true.
- **Indexing:** `xs[0]` is the first item. Negative or too-large indexes are errors (no wraparound).
- **Changing an element:** `xs[i] = v` and `grid[i][j] = v` replace one element. Arrays are still values: `ys = xs` followed by `xs[0] = 9` leaves `ys` unchanged, and a function that assigns into a parameter changes only its own copy. The right side is evaluated first, then the indexes, then the assignment. An unshared array is updated in place (so a loop that fills an array is fast); a shared one is copied first. `xs[i] = v` is a runtime error if `i` is out of range, and it only works on arrays (strings are immutable).
- **Scope:** a function sees its parameters, its own variables, then global variables, functions and builtins. Assigning inside a function always creates a local; it never changes a global. `if`/`while`/`for` blocks do not create a new scope.
- **Order:** `fn` and `type` declarations are hoisted, so a function can be called above where it is written. Other statements run top to bottom.
- **Recursion** is limited to 10,000 nested calls.
- **Field access:** `p.x` works on algebraic values whose constructor named that field (`P(x, y)`).

## Layout rules to remember

- Inside `( )` and `[ ]` line breaks are ignored, so a multi-line array or argument list is fine. The flip side: an `if` or `match` **block** cannot be written inside parentheses, because blocks depend on line breaks. Assign it to a variable first (`x = match v ...`) and use `x`.
- A line starting with `|>` continues the previous line.

## Not in the language yet

units of measure that are actually checked, `spawn`, `@kernel`, `diff.grad`, file and system I/O, rigid generics and compile-time trait checking, per-element tuple types, labelled `break`, modules with private types.

## Contracts and effects (v0.0.14)

```
fn half(x: int) -> int uses {}
    requires x % 2 == 0
    ensures result * 2 == x
    idiv(x, 2)
```

`requires` and `ensures` come first in the body of a top-level function and are checked at run time. `result` is the returned value.

`uses { ... }` comes after the return type and lists what the function may do: `Io`, `Fs`, `Net`, `Proc`, `Env`, `Time`, `Random`. `bn check` reports E0113 for anything else, and `dbg` is exempt. A function without `uses` is not restricted. A function received as a parameter is charged to the caller that names it, so `uses {}` on a higher-order function does not promise that running it has no effects.
