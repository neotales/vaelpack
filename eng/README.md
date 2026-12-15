# eng

Repo-local VaelJS (`vjs`) scripts enforced in CI.

- `check-action-pins.vts` — fail-closed YAML 1.2 GitHub Actions pin checker:
  every `uses:` ref must be a 40-char lowercase hex SHA (or a local
  `./.github/actions/...` path), top-level `permissions: {}` is required,
  `actions/checkout` steps must set `persist-credentials: false`, and
  publish jobs must require a tag push. Run with `vjs eng/check-action-pins.vts`.
