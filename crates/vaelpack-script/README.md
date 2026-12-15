# vaelpack-script

Embedded VaelJS configuration runtime for TypeScript/JavaScript config modules, custom builder and packager hooks, and lifecycle callbacks.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. It is consumed internally by `vaelpack-plan`; its optional engine is pinned to `vaeljs-lite-core` 0.0.0-alpha.18.

```toml
[dependencies]
vaelpack-script = { path = "../vaelpack-script", default-features = false, features = ["quickjs"] }
```

## What you can do

- **Evaluate configuration modules:** Supports `vpack.ts`, `.mts`, `.js`, and `.mjs`, `defineConfig` factories, relative imports, and enabled `vael:*` modules.
- **Extend the release pipeline:** Configuration scripts can supply custom build/package callbacks and amend-plan, before/after-build, and before/after-package hooks.
- **Select features:** `quickjs` is the default and activates `vaeljs-lite-core`; `vaeljs` is an alias. Disable defaults to build without the engine.
- **Verify:** `cargo test -p vaelpack-script` runs runtime contract tests; `cargo test -p vaelpack-script --no-default-features` checks the engine-free configuration.

## Licence

[MIT](../../LICENSE)
