# eng

Repo-local VaelJS (`vjs`) scripts enforced in CI.

- `check-action-pins.vts` — fail-closed YAML 1.2 GitHub Actions pin checker:
  every `uses:` ref must be a 40-char lowercase hex SHA (or a local
  `./.github/actions/...` path), top-level `permissions: {}` is required,
  `actions/checkout` steps must set `persist-credentials: false`, guarded
  jobs (version/audit/publish/release names or privileged write permissions)
  must carry the strict job-level tag-push guard with no `||` bypass, and
  privileged jobs must not use cache actions. Run with
  `vjs eng/check-action-pins.vts`.
- `check-action-pins.test.vts` — fixture tests for the checker above
  (valid workflows plus malicious/guarded/cache cases, using temporary
  fixture dirs cleaned up automatically). Run with
  `vjs eng/check-action-pins.test.vts`.
