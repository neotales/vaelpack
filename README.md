# Vaelpack (`vpack`)

`vpack` is a cross-platform Rust build, packaging, and release CLI in the family of GoReleaser and
cargo-dist, ported from `neo-pack` and powered by **`vaeljs-lite-core`** (embedded QuickJS +
erasable TypeScript + `vael:*` standard library).

It supports first-class **`vpack.ts` / `vpack.js`** configuration modules (with async factories,
relative imports, and lifecycle hooks) as well as declarative **`vpack.toml`** and
**`vpack.yaml` / `vpack.yml`** configs.

Release announcements are intentionally decoupled into the separate, zero-bloat **`vpack-notify`**
CLI (`crates/vaelpack-notify`) so notification providers do not bloat `vpack` and can be extracted into
their own repository if desired.

## Workspace Crates

All crates follow the `vaelpack*` naming convention while CLI executables are named `vpack` and
`vpack-notify`:

- `crates/vaelpack` — `vpack` CLI binary
- `crates/vaelpack-plan` — release planner, Go templates, changelog, SBOMs, builders, packagers
- `crates/vaelpack-script` — `vaeljs-lite-core` (QuickJS + TypeScript) config & custom hook runtime
- `crates/vaelpack-archive` — pure-Rust `tar*`, `zip`, `deb`, `rpm`, and `binary` writers
- `crates/vaelpack-checksum` — streaming checksums (`sha1`..`blake3`)
- `crates/vaelpack-github` — offline GitHub dry-run planner + GitHub/GitLab/Gitea/Forgejo HTTP client
- `crates/vaelpack-gpg` — bounded detached GPG signing backend
- `crates/vaelpack-notify` — standalone `vpack-notify` release announcement CLI

Shared Neotales crates are pulled directly from crates.io: `vaeljs-lite-core`, `neotales-args`,
`neotales-exec`, `neotales-dotenv`, `neotales-env`, `neotales-gotmpl`, and `neotales-sprig`.

## Quick Start (`vpack.ts`)

```sh
cargo build --release --bin vpack --bin vpack-notify
```

Scaffold a new TypeScript configuration and emit TypeScript definitions for IDE autocomplete:

```sh
vpack init --ts --name my-app
vpack schema --dts > vpack.d.ts
```

Example `vpack.ts`:

```ts
export default defineConfig((ctx) => ({
  project: {
    name: "my-app",
    version: ctx.snapshot ? `0.0.0-snapshot-${ctx.git.shortCommit || "dev"}` : "1.0.0",
    description: "Cross-platform CLI",
    homepage: "https://example.org/my-app",
    license: "MIT",
  },
  dist: "dist",
  // Normalized default architectures: amd64, arm64, x86, arm, riscv64.
  // Override with `archPreset` ("vael" | "go" | "rust" | "dotnet" | "node" | "debian" | "rpm" | "pacman" | "winget" | "scoop")
  // and/or `archOverrides: { amd64: "x64" }`.
  targets: [
    { os: "linux", arch: "amd64" },
    { os: "linux", arch: "arm64" },
    { os: "macos", arch: "arm64" },
    { os: "windows", arch: "amd64" },
  ],
  artifacts: [
    {
      id: "my-app",
      path: "target/vpack/my-app-{os}-{arch}",
      matrix: true,
      build: { tool: "rust" },
    },
  ],
  packages: [
    {
      format: "tar.gz",
      artifacts: ["my-app"],
      nameTemplate: "{{ .ProjectName }}_{{ .Version }}_{{ .Os | title }}_{{ .Arch }}",
      wrapInDirectory: true,
      formatOverrides: [{ os: "windows", format: "zip" }],
    },
  ],
  checksums: { algorithms: ["sha256", "blake3"] },
  sbom: { formats: ["spdx", "cyclonedx"] },
  changelog: {
    sort: "asc",
    groups: [
      { title: "Features", regexp: "^feat" },
      { title: "Bug Fixes", regexp: "^fix" },
    ],
  },
}));
```

Run the pipeline:

```sh
vpack plan
vpack build
vpack package
vpack changelog
vpack announce --dry-run
```

`defineConfig` accepts either a plain object or a sync/async factory `defineConfig((ctx) => ...)`
receiving `ctx.cwd`, `ctx.projectDir`, `ctx.env`, `ctx.dotenv` (parsed from `.env` and `--env-file`
via `neotales-dotenv` / `neotales-env`), `ctx.git`, `ctx.snapshot`, `ctx.nightly`, plus file and
process helpers (`ctx.readText`, `ctx.readJson`, `ctx.writeText`, `ctx.exists`, `ctx.exec`,
`ctx.which`, `ctx.envGet`).

Artifacts and packages can also supply custom TypeScript/JavaScript build and packager functions
directly via `build: { run(ctx) { ... } }` (or `build: (ctx) => ...`) and
`{ format: "custom", run(ctx) { ... } }`.

Configuration auto-discovery checks in order: `vpack.ts`, `vpack.mts`, `vpack.js`, `vpack.mjs`,
`vpack.toml`, `vpack.yaml`, `vpack.yml`.

## Supported Builders

| Builder | Tool Value | Notes |
| --- | --- | --- |
| Rust | `rust` / `cargo` | Workspace + `cargo metadata` + target matrix |
| Go | `go` | Cross-compile via `GOOS`/`GOARCH`/`CGO_ENABLED=0` |
| Odin | `odin` | Native & cross target matrix |
| Zig | `zig` | `zig build-exe` + `-target` matrix |
| .NET | `dotnet` | `dotnet publish` self-contained single-file RID matrix + `.NET` tools via `nuget` |
| Deno | `deno` | `deno compile` target matrix |
| Bun | `bun` | `bun build --compile` target matrix |
| Node.js | `node` | Node Single Executable Application (`--build-sea`) |
| Python (`uv`) | `uv` | Offline `uv` + PyInstaller executable bundle |
| Ruby | `ruby` | Matz's **Spinel** AOT compiler (`spinel`, `--rbs`, `--int-overflow`, `--target`), standalone `wrapper`, or `gem` |
| Custom | `command` | Shell-free literal argv (`neotales-args`) |

## Supported Package Formats

Run `vpack formats` to inspect all recognized formats.

### Core Release Targets
- **Windows**: `msi` / `wix` (WiX v4 `.wxs` authoring + optional `wix build`), `winget` (WinGet 1.10 manifest), `choco` / `chocolatey` (`.nuspec`, `chocolateyinstall.ps1`, `VERIFICATION.txt`, pure-Rust `.nupkg`), `scoop` (Scoop bucket manifest), `msix` / `appx` (`AppxManifest.xml` + pure-Rust OPC ZIP + optional `makeappx`), `install.ps1`, `remote-ps1`
- **Linux**: `deb` (pure-Rust `.deb`, single + matrix), `rpm` (pure-Rust `.rpm`, single + matrix), `pacman` (`makepkg`, pure-Rust `native` `.pkg.tar.gz`, and AUR `PKGBUILD` + `.SRCINFO`), `flatpak` (Flatpak YAML manifest + `.desktop` + AppStream `.metainfo.xml` + optional `flatpak-builder`), `install.sh`, `remote-sh`
- **Containers**: `docker` / `oci` (pure-Rust OCI Image Layout v1.1 tarball without Docker daemon, `Dockerfile` generation, and `docker buildx`)
- **macOS & BSD**: `brew` (Homebrew Formula + Homebrew Cask), `ports` (FreeBSD Ports `Makefile`, `distinfo`, `pkg-descr`, `pkg-plist`), plus pure-Rust macOS Mach-O universal (`FAT_MAGIC`) binary assembly
- **Language Ecosystems & Archives**: `npm` (`.tgz`, single + matrix), `nuget` (`.NET` tool `.nupkg`), `cargo-binstall`, `tar`, `tar.gz`, `tar.xz`, `tar.zst`, `zip`, `binary`

### Cross-platform installers

`install.sh` and `install.ps1` copy a binary shipped beside the script. Release-mode `remote-sh`
and `remote-ps1` download a matching archive and verify it against the version's SHA-256 manifest
before extracting. See [the complete example](examples/cross-platform-installers/vpack.ts).
Release assets live under `<base_url>/v<VERSION>/`; `latest.txt`, if used, lives at the base URL.
On Windows use PowerShell or Git Bash with `bsdtar` (Windows system `tar.exe` also works).

Use `--install-dir` / `-InstallDir` to select the bin directory directly, `--prefix` / `-Prefix`
to install under a prefix's `bin`, or `--system` / `-System` for the OS-wide directory. Without
these flags, installers try `<APP>_INSTALL_DIR`, then `XDG_BIN_HOME`, then the platform default.
Use `--help` / `-Help` for other options, `--check` / `-Check` to preview without downloading,
and `--self-test` / `-SelfTest` to verify installer checks offline without installing.

## GoReleaser & GoReleaser Pro Capabilities

- **Templates**: Go `text/template` + deterministic Sprig helpers (`neotales-gotmpl` + `neotales-sprig`)
- **Includes & Monorepo**: merge sub-configs (`includes`) across TS/JS/TOML/YAML
- **Snapshot & Nightly**: `--snapshot` and `--nightly` version rewriting
- **Partial / Split Builds**: `--target <os-arch>` filtering for parallel CI runners
- **Archive Extras**: `nameTemplate`, `wrapInDirectory`, extra `files`, `formatOverrides`
- **Checksums & Signing**: `sha1`, `sha256`, `sha384`, `sha512`, `blake2b`, `blake2s`, `blake3`, split per-file checksums, standalone bounded GPG signing (`vpack sign`), and configurable `[sign]` hooks (`gpg`, `cosign`, custom literal-argv `command`)
- **SBOMs**: Integrated SPDX 2.3 JSON and CycloneDX 1.5 JSON (`[sbom]` and `vpack sbom`, plus hardened `experimental-sbom`)
- **Changelogs**: Git commit grouping by regex/conventional commits, `exclude`/`include` filters, sorting, and header/footer (`vpack changelog`)
- **Forge Publishing**: Local `dir`, offline GitHub dry-run (`vpack publish --to github --dry-run`), and GitHub/GitLab/Gitea/Forgejo HTTPS release client (`vpack-github::forge`)

## Standalone Notification CLI (`vpack-notify`)

`crates/vaelpack-notify` builds a tiny standalone executable (`vpack-notify`) with zero dependency on
`vaelpack-plan` or QuickJS.

Supported providers (`vpack-notify providers`):
`slack`, `discord`, `teams`, `mattermost`, `mastodon`, `bluesky`, `telegram`, `webhook`.

```sh
# Dry-run single channel (never reads secrets or sends network traffic)
vpack-notify send \
  --provider slack \
  --title "my-app v1.0.0" \
  --message "Highlights..." \
  --webhook-url-env SLACK_WEBHOOK_URL \
  --dry-run

# Or drive from vpack.ts `[announce]` section
vpack announce --dry-run
```

## Development Gates

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
```

Optional desktop GUI (`eframe`) is opt-in behind `--features gui` in `crates/vaelpack`.


## CI, security, and releases

GitHub Actions validates pushed branches and pull requests on the self-hosted Linux AMD64 runner
with Rust 1.100.0. CI runs formatting, Clippy, workspace tests, and the `vaelpack` release
integration test without default features. Security checks run daily at 03:38 UTC and use
cargo-deny to inspect advisories, licenses, duplicate dependencies, and dependency sources.
Dependabot checks Cargo and GitHub Actions weekly.

Version tags (`v*`) trigger builds of both CLI binaries. The workflow attaches the Linux AMD64
binaries, SHA-256 checksums, and an SBOM limitation notice. The experimental SBOM command emits
only a selected-file inventory; it is not a complete dependency SBOM, provenance statement, or
supply-chain completeness claim, so the workflow does not mislabel it as one. crates.io publishing
is not enabled, and no registry credentials are stored in workflows.

The release orchestrator supports `--skip-build`, `--skip-publish`, `--skip-announce`,
`--publish-dir`, `--publish-forge`, `--publish-git-repo`, `--file`, `--push`,
and `--dry-run`, in addition to `--snapshot`, `--nightly`, and `--target`. The CLI binaries remain
in `crates/`; moving them into `apps/` is planned for a CLI refactor.
