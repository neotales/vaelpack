# Vaelpack (`vpack`) Roadmap & Milestones

Vaelpack is a Rust release, build, and packaging CLI succeeding `neo-pack`, powered by
`vaeljs-lite-core` (QuickJS + TypeScript + `vael:*`) for first-class `vpack.ts` / `vpack.js`
configuration alongside TOML and YAML.

## Milestones

### M1 — Core Port (`neo-pack` → `vaelpack`)
- [x] Workspace ported on `dev` branch (`vpack`, `vpack-plan`, `vpack-script`, `vpack-archive`, `vpack-checksum`, `vpack-github`, `vpack-gpg`, `neotales-args`, `neotales-process`)
- [x] Existing archives (`tar`, `tar.gz`, `tar.xz`, `tar.zst`, `zip`), installers (`install.sh`, `install.ps1`, `remote-sh`), packages (`deb`, `rpm`, `pacman`, `winget`, `scoop`, `brew`, `npm`, `nuget`, `cargo-binstall`), checksums, GPG signing, GitHub dry-run, SPDX SBOM, TUI, and optional GUI feature

### M2 — VaelJS (`vaeljs-lite-core`) First-Class `vpack.ts` / `vpack.js`
- [ ] Replace raw `rquickjs` with `vaeljs-lite-core` (`=0.0.0-alpha.5`)
- [ ] First-class `vpack.ts`, `vpack.mts`, `vpack.js`, `vpack.mjs` evaluation with `defineConfig`, async config factories `(ctx) => config`, relative TS/JS imports, and `vael:*` builtins
- [ ] Lifecycle hooks (`amendPlan`, `beforeBuild`, `afterBuild`, `beforePackage`, `afterPackage`)
- [ ] Idiomatic camelCase + plural TS/JS schema normalization alongside TOML/YAML schema 1
- [ ] `types/vpack.d.ts`, `vpack init [--ts|--js|--toml|--yaml]`, and `vpack schema`

### M3 — GoReleaser & GoReleaser Pro Core Features
- [ ] Go `text/template` + Sprig rendering (`neotales-gotmpl` + `neotales-sprig`)
- [ ] Git metadata + grouped Changelog generation (conventional commits, regex groups, filters, header/footer)
- [ ] `--snapshot` and `--nightly` release modes
- [ ] Partial / Split builds (`--target` filtering), `includes`, and `monorepo` composition
- [ ] Before/after command hooks (shell-free literal argv) + JS/TS hooks
- [ ] Archive extra `files`, `wrap_in_directory`, `format_overrides`, `name_template`
- [ ] Universal binaries (macOS Mach-O fat binary / lipo assembly)
- [ ] Integrated SPDX 2.3 + CycloneDX 1.5 SBOM emission and split checksums
- [ ] Configurable signing hooks (GPG, Cosign, custom command)

### M4 — Builders (10 Ecosystems + Command)
- [ ] `go` (matrix cross-compile via `GOOS`/`GOARCH`)
- [ ] `rust` / `cargo` (workspace + target matrix + `cargo metadata`)
- [ ] `odin` (matrix target builds)
- [ ] `zig` (matrix cross-compile via `-target`)
- [ ] `dotnet` (`dotnet publish` + RID matrix + `.NET` tools via `nuget`)
- [ ] `deno` (`deno compile` matrix)
- [ ] `bun` (`bun build --compile` matrix)
- [ ] `node` (Node SEA single executable)
- [ ] `uv` (Python executable packaging via `uv` + PyInstaller)
- [ ] `ruby` (Matz's **Spinel** AOT compiler `spinel -o ... --target=... --rbs ... --int-overflow=...`, plus Ruby wrapper/gem modes)
- [ ] `command` (literal argv custom builder)
- *(C / C++ deep toolchain options deferred to a later milestone; existing basic `cc` compatibility retained)*

### M5 — Core Milestone Formats: Windows & Linux
- [ ] `msi` / `wix` (WiX v4 `.wxs` authoring + optional `wix build` invocation)
- [ ] `winget` (singleton + multi-file WinGet 1.10 manifests)
- [ ] `choco` / `chocolatey` (`.nuspec`, `tools/chocolateyinstall.ps1`, `tools/VERIFICATION.txt`, pure-Rust `.nupkg`)
- [ ] `msix` / `appx` (`AppxManifest.xml` + pure-Rust OPC `.msix`/`.appx` package + optional `makeappx`)
- [ ] `deb` (single + target matrix pure-Rust `.deb`)
- [ ] `flatpak` (Flatpak YAML/JSON manifest, `.desktop`, AppStream `.metainfo.xml`, optional `flatpak-builder`)
- [ ] `rpm` (single + target matrix pure-Rust `.rpm`)
- [ ] `scoop` (single + multi-arch bucket manifest)
- [ ] `remote-ps1` (HTTPS SHA-256 verified PowerShell installer)

### M6 — Core Milestone Formats: Containers, macOS, BSD & Arch
- [ ] `docker` / `oci` (Dockerfile emission + pure-Rust OCI Image Layout v1.1 + optional `docker build`/`buildx`)
- [ ] `brew` (single + multi-platform `on_macos`/`on_linux` Formula + Homebrew Cask)
- [ ] `ports` (FreeBSD Ports `Makefile`, `distinfo`, `pkg-descr`, `pkg-plist`)
- [ ] `pacman` (PKGBUILD, `.SRCINFO`, `makepkg`, and pure-Rust `.pkg.tar.zst`/`.pkg.tar.gz`)
- [ ] `npm` (single, matrix, and meta-package with `optionalDependencies`)

### M7 — Standalone Notification CLI (`vpack-notify`) & Forge Publishers
- [ ] Separate zero-bloat `vpack-notify` crate/CLI (extractable to its own repository)
- [ ] Announcement providers: Slack, Discord, Microsoft Teams, Mattermost, Mastodon, Bluesky, Telegram, Generic Webhook (`ureq` + `rustls`, `--dry-run`, `--payload`)
- [ ] `vpack announce` bridge to `vpack-notify`
- [ ] Forge release publishers in `vpack-github`: GitHub, GitLab, Gitea, Forgejo (dry-run + real REST API upload)

### M8 — Verification, Binary Size Audit & Documentation
- [ ] Full workspace `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all-features`
- [ ] End-to-end CLI smoke tests (`vpack.ts`, `vpack.js`, `vpack.toml`, `vpack.yaml`, `vpack-notify`)
- [ ] Release binary size comparison (`vpack` vs `vpack-notify`)
- [ ] Complete `README.md` and `examples/`
