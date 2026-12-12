# Shelter repository instructions

## Local builds

- Build from the repository root with `cargo build --locked`.
- Run `cargo test --locked` from the repository root for automated tests.
- See `USAGE.md` for desktop dependencies and `torrent-runtime/README.md` for the optional torrent engine.

## Implementation style

- Write the simplest code that meets the verified requirement.
- Do not add defensive checks, fallback paths, or abstractions for speculative cases.
- Add defensive code only for a reproduced failure, a platform constraint, or a clear data-safety invariant.
- Reuse an existing abstraction when it keeps the code smaller and clearer. Do not force reuse when it adds indirection.
- Keep fixes focused. Remove temporary diagnostics and experimental code before completion.
