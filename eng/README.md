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
   silently skipping.
4. Record the target (from `atlas/eng/vars`), commit, interpreter/toolchain
   versions, and exact command outcomes in the change description. If any
   required lane fails or is skipped, fix and re-run; do not merge on an
   unverified platform.
