# vaelpack-plan

Configuration loading, release planning, builders, package writers, and local release orchestration used by the `vpack` CLI.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. Add it as a workspace path dependency:

```toml
[dependencies]
vaelpack-plan = { path = "../vaelpack-plan" }
```

## What you can do

- **Load configuration:** `vaelpack_plan::load(&path)` returns a validated `Plan`; `load_with_options` accepts `LoadOptions` for configuration loading.
- **Build and package:** `vaelpack_plan::build(&plan)` executes planned builders, while `package(&plan)` emits configured package formats. `publish_dir` copies planned release outputs into a directory.
- **Use feature gates:** `quickjs` enables the script runtime, `vaeljs` aliases `quickjs`, and `vaelget` (enabled by default) enables native Vaelget package and registry integration.
- **Verify:** `cargo test -p vaelpack-plan` exercises planning and package generation; `cargo test -p vaelpack-plan --no-default-features` checks the no-Vaelget build.

## Licence

[MIT](../../LICENSE)
