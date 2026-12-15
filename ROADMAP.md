# Vaelpack (`vpack`) Roadmap & Milestones

Vaelpack is a Rust release, build, and packaging CLI succeeding `neo-pack`, powered by
`vaeljs-lite-core` (QuickJS + TypeScript + `vael:*`) for first-class `vpack.ts` / `vpack.js`
configuration alongside TOML and YAML.

## Milestones

### M1 — Core Port (`neo-pack` → `vaelpack`)
- [x] Workspace ported on `dev` branch with `vaelpack*` crates (`vaelpack`, `vaelpack-plan`, `vaelpack-script`, `vaelpack-archive`, `vaelpack-checksum`, `vaelpack-github`, `vaelpack-gpg`, `vaelpack-notify`) and CLI binaries `vpack` + `vpack-notify`, using crates.io `neotales-args`, `neotales-exec`, `neotales-dotenv`, `neotales-env`, `neotales-gotmpl`, `neotales-sprig`, and `vaeljs-lite-core`
- [x] Existing archives (`tar`, `tar.gz`, `tar.xz`, `tar.zst`, `zip`), installers (`install.sh`, `install.ps1`, `remote-sh`), packages (`deb`, `rpm`, `pacman`, `winget`, `scoop`, `brew`, `npm`, `nuget`, `cargo-binstall`), checksums, GPG signing, GitHub dry-run, SPDX SBOM, TUI, and optional GUI feature

### M2 — VaelJS (`vaeljs-lite-core`) First-Class `vpack.ts` / `vpack.js`
- [x] Replaced raw `rquickjs` with `vaeljs-lite-core` (`=0.0.0-alpha.18`)
- [x] First-class `vpack.ts`, `vpack.mts`, `vpack.js`, `vpack.mjs` evaluation with `defineConfig`, async config factories `(ctx) => config`, relative TS/JS imports, and `vael:*` builtins
- [x] Lifecycle hooks (`amendPlan`, `beforeBuild`, `afterBuild`, `beforePackage`, `afterPackage`)
- [x] Idiomatic camelCase + plural TS/JS schema normalization alongside TOML/YAML schema 1
- [x] `types/vpack.d.ts`, `vpack init [--ts|--js|--toml|--yaml]`, and `vpack schema [--dts|--json]`

### M3 — GoReleaser & GoReleaser Pro Core Features
- [x] Go `text/template` + Sprig rendering (`neotales-gotmpl` + `neotales-sprig`)
- [x] Git metadata + grouped Changelog generation (conventional commits, regex groups, filters, header/footer)
- [x] `--snapshot` and `--nightly` release modes
- [x] Partial / Split builds (`--target` filtering), `includes`, and `monorepo` composition
- [x] Before/after command hooks (shell-free literal argv) + JS/TS hooks
- [x] Archive extra `files`, `wrap_in_directory`, `format_overrides`, `name_template`, `binary`
- [x] Pure-Rust universal binaries (macOS Mach-O `FAT_MAGIC` assembly)
- [x] Integrated SPDX 2.3 + CycloneDX 1.5 SBOM emission and split checksums
- [x] Configurable signing hooks (`gpg`, `cosign`, custom literal-argv `command`)

### M4 — Builders (10 Ecosystems + Command)
- [x] `go` (matrix cross-compile via `GOOS`/`GOARCH`)
- [x] `rust` / `cargo` (workspace + target matrix + `cargo metadata`)
- [x] `odin` (matrix target builds)
- [x] `zig` (matrix cross-compile via `-target`)
- [x] `dotnet` (`dotnet publish` + RID matrix + `.NET` tools via `nuget`)
- [x] `deno` (`deno compile` matrix)
- [x] `bun` (`bun build --compile` matrix)
- [x] `node` (Node SEA single executable)
- [x] `uv` (Python executable packaging via `uv` + PyInstaller)
- [x] `ruby` (Matz's **Spinel** AOT compiler `spinel -o ... --target=... --rbs ... --int-overflow=...`, plus `wrapper` and `gem` modes)
- [x] `command` (literal argv custom builder)
- *(Deep C / C++ toolchain matrices deferred to a later milestone; existing basic `cc` compatibility retained)*

### M5 — Core Milestone Formats: Windows & Linux
- [x] `msi` / `wix` (WiX v4 `.wxs` authoring + optional `wix build` invocation)
- [x] `winget` (WinGet 1.10 singleton + multi-file `version`/`installer`/`locale` manifests)
- [x] `choco` / `chocolatey` (`.nuspec`, `tools/chocolateyinstall.ps1`, `tools/VERIFICATION.txt`, pure-Rust `.nupkg`)
- [x] `msix` / `appx` (`AppxManifest.xml` + pure-Rust OPC `.msix`/`.appx` package + optional `makeappx`)
- [x] `deb` (single + target matrix pure-Rust `.deb`)
- [x] `flatpak` (Flatpak YAML manifest, `.desktop`, AppStream `.metainfo.xml`, optional `flatpak-builder`)
- [x] `rpm` (single + target matrix pure-Rust `.rpm`)
- [x] `scoop` (Scoop single + multi-architecture bucket manifest with `checkver` & `autoupdate`)
- [x] `remote-ps1` (HTTPS SHA-256 verified PowerShell installer)

### M6 — Core Milestone Formats: Containers, macOS, BSD & Arch
- [x] `docker` / `oci` (pure-Rust OCI Image Layout v1.1 tarball, `Dockerfile` emission, and optional `docker buildx`)
- [x] `brew` (Homebrew single + multi-platform `on_macos`/`on_linux` Formula + Homebrew Cask)
- [x] `macos-pkg` (macOS `Distribution.xml` + `PackageInfo` staging bundle + `pkgbuild`/`productbuild`)
- [x] `ports` (FreeBSD Ports `Makefile`, `distinfo`, `pkg-descr`, `pkg-plist`)
- [x] `pacman` (`makepkg`, pure-Rust `native` `.pkg.tar.gz`, and AUR `PKGBUILD` + `.SRCINFO`)
- [x] `npm` (single + target matrix `.tgz`)

### M7 — Standalone Notification CLI (`vpack-notify`) & Forge Publishers
- [x] Separate zero-bloat `vpack-notify` crate/CLI (extractable to its own repository)
- [x] Announcement providers: Slack, Discord, Microsoft Teams, Mattermost, Mastodon, Bluesky, Telegram, Generic Webhook (`ureq` + `rustls`, `--dry-run`, `--payload`)
- [x] `vpack announce` bridge to `vpack-notify`
- [x] Forge release publishers in `vaelpack-github`: GitHub, GitLab, Gitea, Forgejo (dry-run + real HTTPS REST API upload)
- [x] Unified `vpack release` orchestrator and `vpack publish --to git-repo` (Homebrew Tap / Scoop Bucket / WinGet / AUR commit publisher)

### M8 — Verification, Binary Size Audit & Documentation
- [x] Full workspace `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
- [x] `--no-default-features` verification (`vpack` without QuickJS)
- [x] Release binary build & size comparison (`vpack` vs `vpack-notify`)
- [x] End-to-end CLI smoke tests (`vpack.ts`, `vpack.js`, `vpack.toml`, `vpack-notify`)
- [x] Complete `README.md`, `types/vpack.d.ts`, and `examples/`

## Follow-Up / Future Milestones
- Deep C / C++ builder matrices (CMake, Meson, Zig CC, MSVC/Clang/GCC sysroots)
- Multi-file WinGet 1.10 PR automation & Homebrew Tap / Scoop Bucket / AUR git push publishers
- Native `Vaelhoard` registry publishing & `Vaelspire` OIDC workload identity tokens
- Apple code-signing & notarization (`macos-pkg`) and Windows Authenticode signing

### Repository automation and layout
- [x] Add root repository guidance, per-crate READMEs, dependency policy, and pinned CI/security/release workflow scaffolding.
- [ ] When refactoring the CLI binaries, move `vpack` and `vpack-notify` from `crates/` into `apps/` and update workspace documentation and release artifacts.
- [ ] Enable trusted crates.io publishing only after release credentials and provenance policy are established; tag builds currently validate and build without publishing.

- Vaelget/`.vpkg` integration is deferred until the `vaelget-*` crates graduate from `prototypes` and publish to crates.io.
