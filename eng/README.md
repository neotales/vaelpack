# eng

Repo-local VaelJS (`vjs`) scripts enforced in CI.

- `check-action-pins.vts` — fail-closed YAML 1.2 GitHub Actions pin checker:
  every `uses:` ref must be a 40-char lowercase hex SHA (or a local
  `./.github/actions/...` path), top-level `permissions: {}` is required,
  `actions/checkout` steps must set `persist-credentials: false`, guarded
  jobs (version/audit/publish/release names or privileged write permissions)
  must carry the strict job-level tag-push guard with no `||` bypass, and
  privileged jobs must not use cache actions. Job and job-key indents are
  discovered dynamically (never hard-coded) and scanned across each whole
  job block, before and after `steps:`. Run with
  `vjs eng/check-action-pins.vts`.
- `check-action-pins.test.vts` — fixture tests for the checker above
  (valid workflows plus malicious/guarded/cache cases, using temporary
  fixture dirs cleaned up automatically). Run with
  `vjs eng/check-action-pins.test.vts`.
- `verify-release-latest.vts` — verify a downloaded/staged release
  directory for the `latest` pointer: `latest.txt` matches the version,
  `install.sh --self-test`/`--check` pass, packaged `vpack` and
  `vpack-notify` report the expected `--version`/`--help`, and an
  unpinned install through a local loopback HTTPS
  `/releases/latest/download/latest.txt` redirect (302 to the pinned
  version path) installs a working binary. Temporary files and the
  loopback server are cleaned up automatically. Run with
  `vjs eng/verify-release-latest.vts <verify-dir> <version>`.

## Cross-platform SSH verification (mandatory)

The self-hosted GitHub runner advertises only `linux-amd64` and
`ubuntu-latest`. Do **not** queue `macos-latest` or `windows-latest` (or any
other nonexistent runner label): on this runner those jobs queue forever.
Windows and macOS validation instead runs over SSH against the Tailscale
targets below, and is a mandatory, independently verifiable gate before
merge/release — a green Linux CI run alone is not sufficient.

Resolve every host, user, and address exclusively from
`$NEOTALES_WORK_DIR/atlas/eng/vars/index.ts` (see also
`$NEOTALES_WORK_DIR/atlas/infra/`). Never hard-code hostnames, usernames, or
addresses in this repository, in workflow files, or in scripts.

Procedure, for the exact commit being landed:

1. Resolve the macOS (`x86_64`) and Windows (`x86_64`) targets from
   `atlas/eng/vars` and connect over SSH (agent-authenticated; never print
   or copy private keys).
2. On each target, sync this repository at the exact commit (clean tree)
   and use the pinned Rust 1.100.0 toolchain.
3. Run, and require zero failures/skips in the required lanes:

   ```sh
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace --no-fail-fast
   cargo test -p vaelpack --no-default-features --test release hook_requires_quickjs_feature
   ```

   On Windows, additionally run the PowerShell installer lanes under both
   Windows PowerShell 5.1 and PowerShell 7 (`powershell` and `pwsh`) so the
   real HTTPS-to-HTTP redirect test executes on each interpreter instead of
   silently skipping. Windows Git Bash validation is also mandatory:
   `windows_git_bash_local_and_release_installers` (included in
   `cargo test --workspace --no-fail-fast`) runs the generated `install.sh`
   and release shell installer under the real Git Bash (`bash.exe`), the
   real Windows `System32\tar.exe`, and the real Git `curl`. The test
   panics loudly when Git Bash is not found on Windows; do not substitute
   a PowerShell-only run for it.

   The self-hosted `linux-amd64` runner advertises no nested-container
   runtime (see `$NEOTALES_WORK_DIR/atlas/infra/build-runner.md`), so the
   default CI lane cannot require a Docker daemon unconditionally: the
   buildx interop test skips there unless the opt-in
   `require_docker_buildx` workflow-dispatch input sets
   `VPACK_REQUIRE_DOCKER_BUILDX=1`. A Docker-capable workstation must
   therefore run the required mode as a mandatory pre-push/release gate:

   ```sh
   VPACK_REQUIRE_DOCKER_BUILDX=1 cargo test -p vaelpack --offline --test formats_interop
   ```

   In required mode, a missing `docker`, a missing daemon
   (`docker info`), or a missing buildx fails loudly with diagnostics
   instead of skipping; the `linux/arm/v7` and `linux/arm64` OCI platform
   descriptors are then asserted unconditionally.
4. Record the target (from `atlas/eng/vars`), commit, interpreter/toolchain
   versions, and exact command outcomes in the change description. If any
   required lane fails or is skipped, fix and re-run; do not merge on an
   unverified platform.

`release.yml` relies on GitHub tag protection / immutable tags configured
in the repository settings: the workflow verifies tag identity before
promotion, but that check is not atomic with promotion, so protected or
immutable release tags in repo settings are the enforcement backstop.
