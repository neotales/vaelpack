# vaelpack-github

Offline asset planning and HTTPS release publishing for GitHub, GitLab, Gitea, and Forgejo.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. The public forge API is under `vaelpack_github::forge`:

```toml
[dependencies]
vaelpack-github = { path = "../vaelpack-github" }
```

## What you can do

- **Plan a forge release:** Construct a `ForgeReleaseRequest` and call `forge::plan_release` to produce a dry-run plan; it does not confirm that the remote tag or release exists.
- **Publish a release:** `forge::publish_release` performs the HTTPS operation. Supply credentials through the request at runtime; do not log or store tokens in configuration committed to source control.
- **Use the GitHub offline planner:** `Inputs` and `Plan` describe explicitly selected assets and SHA-256 hashes. On Linux it requires trusted procfs; unsupported platforms fail closed.
- **Verify:** `cargo test -p vaelpack-github` runs forge planning, pagination/reconciliation, and snapshot tests.

## Licence

[MIT](../../LICENSE)
