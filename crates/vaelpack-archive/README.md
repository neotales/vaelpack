# vaelpack-archive

Archive and offline package writers used by Vaelpack, including compressed tar, zip, Debian, and RPM output.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only library is not published. Its public entry point is `vaelpack_archive::write`; `write_with_options` accepts `ArchiveOptions`.

```toml
[dependencies]
vaelpack-archive = { path = "../vaelpack-archive" }
```

## What you can do

- **Write an archive:** `write(format, output, artifacts)` selects the format by name and writes the supplied artifact paths; unsupported formats and invalid requests return the crate's `Error`.
- **Use package modules:** `vaelpack_archive::deb` and `vaelpack_archive::rpm` expose the Debian and RPM writers used by the planner.
- **Verify:** `cargo test -p vaelpack-archive` runs the crate checks; `cargo test -p vaelpack --test release` covers archive/package behavior through the CLI-facing integration path.

## Licence

[MIT](../../LICENSE)
