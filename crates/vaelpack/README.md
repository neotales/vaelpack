# vaelpack

The `vpack` command-line application plans, builds, packages, and publishes releases. It supports TOML/YAML configuration and TypeScript/JavaScript modules through the optional QuickJS runtime.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only package is not published. Build the CLI from the repository root:

```sh
cargo build -p vaelpack --bin vpack
```

## What you can do

- **Plan or execute a release:** `vpack plan`, `vpack build`, `vpack package`, and `vpack release` consume the discovered `vpack.ts`, `vpack.js`, TOML, or YAML configuration. `vpack release --dry-run` previews publishing without performing the remote publish.
- **Select features:** defaults enable `quickjs` and `vaelget`; `--no-default-features` omits them. The `gui` feature enables the optional eframe desktop view.
- **Verify:** `cargo test -p vaelpack --test release` runs the release integration suite; `cargo test -p vaelpack --no-default-features --test release` checks the headless feature configuration.

## Licence

[MIT](../../LICENSE)
