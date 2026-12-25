# Tooling (v0.0.13)

| Command | What it does | Limits |
|---|---|---|
| `bn fmt [--check] [paths]` | 4-space indentation and spacing; refuses to write if the token stream would change | Does not wrap long lines; leaves spacing around `<`, `>` as written |
| `bn test [path] [--filter S]` | Runs each zero-argument `fn test_*` | The file's top-level statements run before each test |
| `bn doc paths [-o OUT.md]` | Markdown from the `#` lines above `fn`, `type`, `const`, `trait` | Top-level declarations only |
| `bn repl` | Interactive session on the tree-walking interpreter | No line editing or history; no notebook |
| `bn debug f.bn` | `s n o c`, `b LINE`, `d LINE`, `p NAME`, `locals`, `bt`, `q` | Stops only in the main file; interpreter only |
| `bn lsp` | Diagnostics, completion, hover, definition, symbols, formatting | Definition and hover work for top-level names in the open file. Point your editor's generic LSP client at `bn lsp` |
| `bn new`, `add`, `remove`, `install` | `bn.toml`, `bn.lock`, `bn_modules/` | No version solving. No hosted registry: `BN_REGISTRY` is a file or https URL of `name = git-url` lines. `add --git` needs `git` |
| `install.sh`, `install.ps1` | Copy a built `bn` onto your PATH | |
| `.github/workflows/release.yml` | Builds binaries when a `v*` tag is pushed | Not yet run |

A package `foo` is a directory with `foo.bn` in it, used with `import foo`.

`bn notebook file.md [-o OUT.md]` runs the ` ```bn ` cells of a Markdown file in one session and writes each cell's output below it. It is a batch runner, not an interactive notebook.

`bn lab [--port N] [--sandbox]` serves an interactive notebook on `127.0.0.1` and prints an address containing a one-time key. Anyone with that address can run code as you, so do not share it. Cells share one session and run one at a time; a cell that never finishes or calls `exit` means restarting `bn lab`.

`bn graph file.bn` prints JSON with each function's type, what it calls, who calls it, its effects, its declared `uses` and its contracts, plus the diagnostics.
