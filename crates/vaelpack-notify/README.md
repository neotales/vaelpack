# vaelpack-notify

Standalone announcement library and `vpack-notify` binary for Slack, Discord, Microsoft Teams, Mattermost, Mastodon, Bluesky, Telegram, and webhooks.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaelpack)

<!-- Add crates.io, docs.rs, and CI badges after the first release. -->

## Install

This workspace-only package is not published. Build its binary from the workspace root:

```sh
cargo build -p vaelpack-notify --bin vpack-notify
```

## What you can do

- **Inspect providers:** Run `vpack-notify providers` to list supported provider identifiers.
- **Send a message:** `vpack-notify send --provider slack --title "Release" --message "What's new" --webhook-url-env SLACK_WEBHOOK_URL` reads the webhook URL from the named environment variable at runtime.
- **Preview safely:** Add `--dry-run` to render the request without reading secrets or making a network request. The library exposes `PROVIDERS`, `Channel`, and `Announcement` for embedded use.
- **Verify:** `cargo test -p vaelpack-notify` runs provider payload and CLI dry-run tests.

## Licence

[MIT](../../LICENSE)
