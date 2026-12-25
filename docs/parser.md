# Banang Parser Reference (M1)

Sources: `src/ast.rs` (tree types and dump printer), `src/parser.rs` (Pratt parser). Entry point: `parser::parse(Vec<Token>) -> Result<Program, ParseError>`.

## Grammar

```
program    := item*
item       := type_decl | fn_decl | stmt
type_decl  := 'type' IDENT '=' variant ('|' variant)* NEWLINE
variant    := IDENT [ '(' field (',' field)* [','] ')' ]
field      := IDENT [ ':' type ]
fn_decl    := 'fn' IDENT '(' [param (',' param)* [',']] ')' ['->' type] block
param      := IDENT [ ':' type ]
block      := NEWLINE INDENT stmt+ DEDENT
stmt       := 'let' IDENT [':' type] '=' expr
            | IDENT '=' expr
            | 'return' [expr]
            | 'while' expr block
            | 'for' IDENT 'in' expr block
            | expr
type       := IDENT [ '[' type (',' type)* ']' | '<' unit '>' ]
unit       := (IDENT | '*' | '/' | INT)+
expr       := Pratt expression (see precedence table in syntax.md)
primary    := INT | FLOAT | STR | 'true' | 'false' | IDENT
            | '(' expr ')' | '[' [expr (',' expr)* [',']] ']'
            | '-' expr | 'not' expr | if_expr | match_expr
if_expr    := 'if' expr block ['else' (if_expr | block)]
match_expr := 'match' expr NEWLINE INDENT arm+ DEDENT
arm        := pattern '=>' (expr NEWLINE | block)
pattern    := atom ('|' atom)*
atom       := '_' | IDENT | CTOR ['(' pattern (',' pattern)* ')'] | literal | '-' number
```

`CTOR` is an identifier starting with an uppercase letter.

## Pratt binding powers

| Operator | Left | Right |
|----------|------|-------|
| `\|>` | 1 | 2 |
| `or` | 3 | 4 |
| `and` | 5 | 6 |
| `not` (prefix) | | 8 |
| comparisons | 9 | 10 |
| `+ -` | 11 | 12 |
| `* / %` | 13 | 14 |
| `-` (prefix) | | 15 |
| call, index, field (postfix) | 17 | |

Higher binds tighter. Left < right gives left associativity. Comparisons chain left (`a < b < c` is `(a < b) < c`); a later milestone may reject that.

## AST summary

- `Program { items }`; `Item` is `Type`, `Fn` or `Stmt`
- `Stmt`: `Let`, `Assign`, `Return`, `While`, `For`, `Expr`
- `ExprKind`: `Int Float Str Bool Ident Interp List Unary Binary Pipe Call Index Field If Match`
- `Interp` holds string pieces and parsed expressions; the parser lexes and parses the text inside each `{...}` separately and adjusts positions so errors point inside the string
- `Pattern`: `Wild Bind Ctor Int Float Str Bool Or`
- Every node that can be reported on carries a `Span { line, col }`
- `Pipe` is kept as its own node; rewriting `a |> f(x)` to `f(a, x)` happens in a later pass, so tools can still see the pipeline

## How blocks and statements end

The lexer emits `Newline` after each logical line and `Indent`/`Dedent` at the next line start. A statement that ends in a block (`if`, `match`, `while`, `for`, `fn`) has already consumed its `Dedent`, so it needs no `Newline` of its own. The parser's `end_stmt` accepts a `Newline`, end of file, a `Dedent`, or the case where the previous token was a `Dedent`.

## The tree dump (`bn parse`)

Statements print as an outline; expressions print as S-expressions with the operator first.

```
prices = (list 10.0 20.5 30.0)
total = (|> (* prices 1.18) sum)
```

`(call f a b)` is a call, `(index t i)` indexing, `(. t name)` field access, `(neg x)` and `(not x)` prefix operators. An `if` or `match` nested inside a larger expression is printed inline as `(if cond [..] [..])`.

## Errors

| Message | Typical cause |
|---------|---------------|
| `expected an expression, found X` | dangling operator, stray indent |
| `expected an indented block, found X` | `fn`/`if`/`while`/`for` with no indented body |
| `expected end of line, found X` | two statements on one line |
| `expected '=>', found X` | match arm without an arrow |
| `a match needs at least one arm` | empty `match` |
| `expected a pattern, found X` | bad token in a pattern |
| `expected a unit such as m or m/s after '<'` | `float<>` |

## Limitations

- `fn` and `type` are top-level only; a nested `fn` gives "expected an expression, found Fn"
- Assignment targets are plain names only (no `a[0] = 1`, no `a.b = 1`)
- No one-line `if cond: expr`; no match guards (`pattern if cond =>`)
- `x = 1` is both "define" and "reassign"; the distinction is decided in M3
- `return` outside a function is not rejected yet
- No lambdas, tuples, ranges, or imports

## Tests

`cargo test` runs 18 tests in `src/parser.rs`: precedence, pipes (including vertical continuation), logic operators, calls/indexing/fields, multiline lists, `match` with or-patterns, `if`/`else if` chains, `if` as a value, loops, typed parameters with units, and three error cases.
