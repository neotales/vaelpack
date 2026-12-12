# vaelpack-gpg

Strict parsing and bounded orchestration for detached GPG signing of release artifact snapshots.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. Its public modules are `runner`, `orchestrate`, and `gpg_backend`:

```toml
[dependencies]
vaelpack-gpg = { path = "../vaelpack-gpg" }
```

## What you can do

- **Validate GPG status:** `Fingerprint::parse` validates full 40- or 64-character fingerprints, and `validate` accepts only the documented bounded status stream and pin set.
- **Run and orchestrate signing:** `runner::run` and `run_dual` bound child-process capture; `orchestrate::sign_and_publish` uses an injected signing backend and immutable captured inputs. This crate does not claim key trust merely from parsing a status stream.
- **Verify:** `cargo test -p vaelpack-gpg` runs parser, runner, snapshot, and orchestration tests. Native GPG tests require explicit test binaries/environment and are ignored by default.

## Licence

[MIT](../../LICENSE)
