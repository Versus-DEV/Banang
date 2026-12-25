# Standard library (v0.0.13)

A failing function stops the program with a runtime error. The `try_` forms return `Result`.

| Area | Functions |
|---|---|
| Files | `read_file(p)`, `write_file(p, s)`, `append_file(p, s)`, `file_exists(p)`, `list_dir(p)`, `make_dir(p)`, `remove_file(p)`, `try_read_file`, `try_write_file` |
| Time | `now()`, `monotonic()`, `sleep(sec)`, `format_time(sec)` (UTC only) |
| Random | `seed(n)`, `random()`, `randint(lo, hi)` (inclusive), `shuffle(xs)`, `choice(xs)`. Not cryptographic |
| Math | `gamma`, `lgamma`, `erf`, `erfc` |
| Collections | `enumerate`, `zip`, `unique`, `chunks(xs, n)`, `heap_push(h, x)`, `heap_pop(h)` (returns `(smallest, rest)`) |
| Text | `lines`, `words`, `regex_match(s, pat)`, `regex_find_all`, `regex_groups`, `regex_replace(s, pat, with)`, `regex_split` |
| JSON | `json_parse`, `json_stringify`, `try_json_parse`, `is_null`. `null` becomes unit |
| Program | `args()`, `env(name)` (empty if unset), `exit(code)`, `assert_eq(a, b)` |
| Processes, HTTP | `run_process(cmd, [args])` gives a map `code`, `stdout`, `stderr`; `http_get(url)`, `http_post(url, body, type)`; `try_` forms. HTTP needs `curl` |
| Linear algebra | `dot`, `transpose`, `matmul`, `solve`, `inverse`, `det`, `identity`, `zeros`, `linspace`, `mean`, `variance`, `stdev` (sample), `norm` |

## Limits

- `bn run --sandbox` blocks files, processes, HTTP and `env`. It is not an operating system sandbox, and `import` still reads source files.
- `run_process` has no time limit or output limit.
- Linear algebra is plain Rust on nested arrays (no BLAS), meant for small matrices.
- No raw sockets or servers.
- New builtins run at VM speed, not in the native tier.
