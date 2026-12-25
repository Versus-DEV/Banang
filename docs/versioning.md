# Stability and versioning policy (proposed)

Versions are `MAJOR.MINOR.PATCH`.

- While `MAJOR` is 0, a `MINOR` release may break programs and a `PATCH` release may not. Fixing a crash, a wrong result or a missing error is not a break, even if some program relied on it.
- From 1.0, only a `MAJOR` release may break programs.
- Every breaking change is listed under its version in `diary.md` with what to change.
- Something to be removed is warned about for at least one `MINOR` release first.
- Error codes are never reused with a new meaning.
- Native code, IR output and the wording of messages are not stable.

Releases up to v0.0.x made no such promise. This policy starts at v0.1.0.
