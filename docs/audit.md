# Memory-safety audit of the native tier (v0.0.16)

A self-review of `src/native.rs` by the implementer's assistant, not an independent audit. No tool such as Miri or AddressSanitizer was run, and Miri cannot execute JIT code.

## Found and fixed

**Use after free in the array view cache.** The cache held 16 views and evicted the oldest while building the arguments of a call, so a call or loop using more than 16 arrays read freed memory and crashed. Eviction now happens after the native code returns; 256 live views make the call fall back to the VM. Test: `many_arrays_in_one_native_loop_do_not_crash`.

## Reviewed, no fault found

| Site | Why it holds |
|---|---|
| `out_push`, `bn_pow_int` dereference `RtCtx` | The context is boxed, lives as long as the module, and execution is single threaded |
| `bn_out_str` builds a slice | String literals are boxed and kept in `strs` for the life of the module |
| Two `transmute`s of finalized functions | The signatures are declared with the module's default calling convention and match the `extern "C"` types; keep this checked on new platforms |
| Array indexing in generated code | Unsigned comparison against the length before the load |
| Cached array snapshots | The entry holds an `Rc` clone, so the address is not reused and a write copies the array |

## Open

- Correctness of the `transmute`s on Windows and ARM has not been tested.
- Compiled code is never freed, which is a leak in a long REPL session, not a safety fault.
- The review does not cover Cranelift itself.

## Native array arena (v0.0.18, `src/arena.rs`)

Arrays built by native code live in an arena that is cleared after the call, once any result has been copied into an ordinary value. A block never moves. `append` writes past the end only when the view it extends is the longest one on that block, and otherwise copies, so older views never change. The arena holds at most 8,000,000 elements; when it is full the call is abandoned and rerun on the VM, which is safe because a function that can print is never allowed to allocate natively.

Random programs compared against the VM with `tests/fuzz_arrays.py` showed no difference after one crash in the compiler's signature cache was fixed.

`xs[i] = v` (v0.0.19): each written array variable has a flag saying the variable is the only holder of its array. The flag is cleared whenever the array is read as a whole value or the variable is assigned; `len`, `sum` and simple indexing do not clear it. A write with the flag clear copies first. The index is checked before the copy and the store.
