# Vaelpack repository guidance

Vaelpack is a Rust CLI workspace providing `vpack` and standalone `vpack-notify`. Read `README.md` and `ROADMAP.md` before changing behavior.

## Layout

This product currently has eight workspace crates under `crates/`; the CLI binaries remain in `crates/vaelpack` and `crates/vaelpack-notify`. Keep this documented flat CLI arrangement while it remains suitable; plan an `apps/` split when refactoring the CLI binary. `vendor/vaelget` is a git submodule and is excluded from the workspace. Examples and TypeScript declarations are part of the user-facing contract.

## Rust and checks

Use the pinned Rust 1.100.0 toolchain, edition 2024, and workspace lints. Do not edit generated/vendor implementation as part of unrelated work. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, and `cargo test --workspace --offline` before submitting. Keep builds offline where possible.

## Release and security

CI runs on every branch. Release only from version tags; never deploy from a working tree. Keep actions and toolchains pinned, use least-privilege permissions, and provide dry-run or validation before publishing. Credentials must be supplied at runtime from GitHub secrets; never print or commit them. Re-running checks and release preparation must be safe.
