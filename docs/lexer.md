# Banang Lexer Reference (M0, updated in M1)

Source: `src/lexer.rs`. Entry point: `pub fn lex(src: &str) -> Result<Vec<Token>, LexError>`.

## Output

A `Vec<Token>`, each with `tok: Tok`, `line`, `col` (1-based). The stream always ends with `Eof`. Every logical line ends with `Newline`, and all open indents are closed with `Dedent` before `Eof`.

## Token reference

| Category | Tokens |
|----------|--------|
| Literals | `Int(i64)`, `Float(f64)`, `Str(String)`, `FStr(parts)` (a string containing `{...}`) |
| Names | `Ident(String)` |
| Keywords | `fn let if else match return for in while type true false and or not` |
| Arithmetic | `Plus Minus Star Slash Percent` |
| Comparison | `EqEq NotEq Lt Le Gt Ge` |
| Assignment | `Eq` (`=`) |
| Arrows | `Arrow` (`->`), `FatArrow` (`=>`) |
| Pipes | `Pipe` (`\|>`), `Bar` (`\|`) |
| Brackets | `LParen RParen LBracket RBracket` |
| Punctuation | `Comma Colon Dot` |
| Layout | `Newline Indent Dedent Eof` |

## Layout rules

1. Indentation is counted in spaces at the start of a logical line.
2. A tab in leading whitespace is an error.
3. Blank lines and `#` comment lines are skipped entirely.
4. Inside `()` or `[]`, newlines and indentation are not significant.
5. `#` starts a comment that runs to end of line.
6. **Pipe continuation (added in M1):** a line whose first non-space characters are `|>` continues the previous line. The lexer removes the previous `Newline` and emits no `Indent`/`Dedent` for that line, so pipelines can be written vertically.

## Literals

- **Integers:** decimal, `_` allowed as a separator. Out of `i64` range is an error.
- **Floats:** digits, `.`, digits, with an optional exponent. `3.14` and `6.02e23` and `2.5E-3` are floats; `1e3` is the float `1000.0`. `3.` is `Int(3)` then `Dot`, and `3e` is `Int(3)` then the name `e` (an `e` only starts an exponent when digits follow it).
- **Strings:** double-quoted, single line. Escapes: `\n \t \" \\ \{ \}`. A `{expr}` inside a string makes it an `FStr`: the lexer splits it into literal pieces and the source text of each expression, and the parser parses that text.
- **Identifiers:** a Unicode letter or `_`, then letters, digits or `_`.

## Errors

| Message | Cause |
|---------|-------|
| `tabs are not allowed for indentation; use spaces` | tab in leading whitespace |
| `inconsistent indentation` | dedent to a width not on the stack |
| `unterminated string` | newline or EOF inside a string |
| `bad escape sequence` | unknown `\x` |
| `unterminated '{' in string` | `{` without a matching `}` on the same line |
| `empty '{}' in string` | `{}` with nothing inside |
| `unmatched '}' in string` | a bare `}`; write `\}` |
| `bad float literal` / `integer literal out of range` | numeric parse failure |
| `unexpected '!'` | `!` not followed by `=` |
| `unexpected character 'c'` | anything else unrecognized |

## Known limitations

- No Unicode math operators yet
- No bracket-mismatch detection (a stray closer can make the nesting depth negative)
- No block comments, raw strings or string interpolation
- Tabs are only caught at the start of a line
