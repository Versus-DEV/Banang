# The `bn` command

## Works today (v0.0.12)

| Command | What it does |
|---------|--------------|
| `bn run <file.bn>` | Type-check, then run on the bytecode VM. A program with type errors is not run. `--no-check` skips the check; `--interp` uses the tree-walking interpreter instead; `--no-native` runs on the VM without the native tier |
| `bn emit ir <file.bn>` | Print the bytecode (`bn emit ast` prints the syntax tree, like `parse`) |
| `bn emit clif <file.bn>` / `bn emit asm <file.bn>` | Print the Cranelift IR / the machine code of the functions the native tier compiles. `--fn NAME` limits to one function, `--args int,float` sets the argument types (default: all `int`, then all `float`). See `native.md` |
| `bn build <file.bn> [-o OUT]` | Type-check, then write a single-file executable (a copy of `bn` with the program embedded; not ahead-of-time compiled). See `native.md` |
| `bn doctor` | Self-test the machine: native code compiles and runs, the three engines agree on a set of programs and errors, `bn build` works. Prints one line per check; exits 1 on failure. See `windows.md` |
| `bn bench <file.bn> [--runs N]` | Run the program on the interpreter, the VM and the VM with native tier N times (default 5), print the best time of each and the speedups, and fail if their outputs differ |
| `bn check <file.bn>` | Type-check without running; prints every error. `--types` also prints inferred types, `--json` prints machine-readable diagnostics (see `types.md`) |
| `bn fix <file.bn>` | Dry run: shows the changes the fixes would make as a diff. Only fixes that are safe (`machine_applicable`) are used, for example removing an unreachable `match` arm. `--all` also uses suggestions: typo corrections and `todo` placeholder arms. `--write` changes the file, `--stdout` prints the result. Fixes are applied in passes until nothing more can be fixed. Exit code 1 if errors remain. Only the file you name is edited; errors in imported modules are reported but not fixed |
| `bn explain [CODE]` | Explain an error code with an example that is rejected and its fix. Without a code, lists all codes |
| `bn lex <file.bn>` | Print the token stream, one `line:col  Token` per line |
| `bn parse <file.bn>` | Parse and print the syntax tree (see `parser.md` for the format) |
| `bn version` | Print the version |
| `bn help` | Print usage |

Warnings (such as an unreachable arm) print as `warning[CODE]` and do not stop `bn run` or make `bn check` fail. Errors print `error[CODE]: message`, `file:line:col`, the source line, a caret and a `help:` line when there is a hint. The codes are listed in `types.md`. Exit code is 1 for lex, parse and runtime errors, 2 for usage or file errors.

## Planned

| Command | Milestone | Purpose |
|---------|-----------|---------|
| `bn fmt <file>` | M2-M3 | Canonical formatter |
| `bn new <name>` | M4 | Scaffold a project |
| `bn lab` (alias `bn repl`) | M5+ | Interactive REPL |
| `bn test [--fuzz]` | M6 | Tests and contract fuzzing |
| `bn build --release` | M7 | Ahead-of-time compilation, LLVM backend |
| `bn graph ...` | M7 | Codebase graph (`.banana/graph.db`) |
| `bn doc` | later | Generate docs |
| `bn add <pkg>` | later | Packages |

## JSON diagnostics (`bn check --json`)

```
{"ok": false,
 "errors": [{
   "code": "E0102", "severity": "error",
   "message": "undefined name 'ff'",
   "file": "a.bn", "line": 7, "col": 7,
   "help": "did you mean `f`?",
   "fixes": [{
     "description": "replace `ff` with `f`",
     "machine_applicable": false,
     "edits": [{"line": 7, "col": 7, "end_line": 7, "end_col": 9, "text": "f"}]
   }]
 }]}
```

- `ok` is true when there are no errors (warnings do not count). The list is called `errors` and holds both errors and warnings; check `severity`.
- Positions are 1-based. An edit replaces the text from `(line, col)` up to but not including `(end_line, end_col)` with `text`. An insertion has equal start and end.
- `machine_applicable: true` means the edit does not change what the program does and can be applied without review. `false` means it is a suggestion that needs a human or agent to confirm (a typo guess, or a `todo` placeholder that must be filled in).
- Syntax errors use the same shape with code E0001 or E0002 and no fixes.
