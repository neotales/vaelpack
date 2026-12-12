# vaelpack-checksum

Bounded-memory checksum calculation for release artifacts with SHA-1, SHA-2, SHA-3, BLAKE2, and BLAKE3 support.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. Use the exported `hash` and `filename` functions from the workspace dependency:

```toml
[dependencies]
vaelpack-checksum = { path = "../vaelpack-checksum" }
```

## What you can do

- **Hash a file:** `vaelpack_checksum::hash("sha256", path)` returns the lowercase hexadecimal digest. Reads are chunked; callers must provide trusted finite inputs and keep files stable if snapshot consistency is required.
- **Choose a manifest name:** `vaelpack_checksum::filename("sha256")` returns `SHA256SUMS`; supported names include `sha1`, `sha256`, `sha384`, `sha512`, `sha3-256`, `sha3-512`, `blake2b`, `blake2s`, and `blake3`.
- **Verify:** `cargo test -p vaelpack-checksum` runs known-vector, multichunk, sparse-file, and error tests.

## Licence

[MIT](../../LICENSE)
