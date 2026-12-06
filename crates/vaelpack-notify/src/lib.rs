//! Lightweight standalone release announcement library (`vpack-notify`).
//!
//! Deliberately decoupled from `vaelpack-plan` and `QuickJS` so it stays tiny and can
//! be moved into its own repository without breaking `vpack`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

/// All supported release announcement providers.
pub const PROVIDERS: &[&str] = &[
    "slack",
    "discord",
    "teams",
    "mattermost",
    "mastodon",
    "bluesky",
    "telegram",
    "webhook",
];

/// Notification failures (never include secret tokens or webhook URLs).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Invalid announcement or provider configuration.
    #[error("{0}")]
    Invalid(String),
    /// Required environment variable containing a webhook URL or token is missing.
    #[error("missing required environment variable `{0}`")]
    MissingEnv(String),
    /// HTTP delivery failed (redacted).
    #[error("delivery to {provider} failed: {reason}")]
    Delivery {
        /// Provider name.
        provider: String,
        /// Redacted error summary.
        reason: String,
    },
}

/// Target channel specification for one platform delivery.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    /// Provider name (see [`PROVIDERS`]).
    pub provider: String,
    /// Environment variable name holding the webhook URL.
    #[serde(default, alias = "webhook_url_env")]
    pub webhook_url_env: Option<String>,
    /// Environment variable name holding the API/bot token.
    #[serde(default, alias = "token_env")]
    pub token_env: Option<String>,
    /// Optional API base URL (e.g. Mastodon instance or Bluesky PDS).
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Optional channel/handle name (Slack/Mattermost/Bluesky handle).
    #[serde(default)]
    pub channel: Option<String>,
    /// Optional chat ID (Telegram).
    #[serde(default, alias = "chat_id")]
    pub chat_id: Option<String>,
}

/// Release announcement payload consumed by `vpack-notify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Announcement {
    /// Project name.
    #[serde(default)]
    pub project: String,
    /// Release version.
    #[serde(default)]
    pub version: String,
    /// Release tag.
    #[serde(default)]
    pub tag: String,
    /// Headline / announcement title.
    pub title: String,
    /// Release summary / body text.
    pub message: String,
    /// Optional public release URL.
    #[serde(default, alias = "release_url")]
    pub release_url: Option<String>,
    /// Target channels to deliver to.
    #[serde(default)]
    pub channels: Vec<Channel>,
}

/// Result of preparing or delivering one channel notification (secrets redacted).
#[derive(Debug, Clone, Serialize)]
pub struct DeliveryReport {
    /// Provider name.
    pub provider: String,
    /// Whether this was a dry-run (no HTTP traffic sent).
    pub dry_run: bool,
    /// Redacted target description (env var name or public endpoint host).
    pub target: String,
    /// Rendered JSON payload for the provider.
    pub payload: Value,
    /// HTTP status code when actually sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

/// Validates and builds the provider-specific JSON payload without reading secrets or sending HTTP.
///
/// # Errors
/// Returns an error if the provider is unsupported or required metadata is missing.
#[allow(clippy::too_many_lines)]
pub fn build_payload(announcement: &Announcement, channel: &Channel) -> Result<Value, Error> {
    if announcement.title.trim().is_empty() && announcement.message.trim().is_empty() {
        return Err(Error::Invalid(
            "announcement requires a non-empty title or message".into(),
        ));
    }
    let full_text = format_text(announcement);
    match channel.provider.as_str() {
        "slack" => {
            let mut blocks = vec![json!({
                "type": "header",
                "text": { "type": "plain_text", "text": announcement.title }
            })];
            blocks.push(json!({
                "type": "section",
                "text": { "type": "mrkdwn", "text": full_text }
            }));
            Ok(json!({
                "text": full_text,
                "blocks": blocks
            }))
        }
        "discord" => {
            let mut embed = serde_json::Map::new();
            embed.insert("title".into(), Value::String(announcement.title.clone()));
            embed.insert(
                "description".into(),
                Value::String(announcement.message.clone()),
            );
            embed.insert("color".into(), Value::from(0x0058_65F2_u32));
            if let Some(url) = &announcement.release_url {
                embed.insert("url".into(), Value::String(url.clone()));
            }
            Ok(json!({
                "content": announcement.title,
                "embeds": [Value::Object(embed)]
            }))
        }
        "teams" => {
            let mut body = vec![
                json!({
                    "type": "TextBlock",
                    "size": "Large",
                    "weight": "Bolder",
                    "text": announcement.title
                }),
                json!({
                    "type": "TextBlock",
                    "wrap": true,
                    "text": announcement.message
                }),
            ];
            if let Some(url) = &announcement.release_url {
                body.push(json!({
                    "type": "ActionSet",
                    "actions": [{
                        "type": "Action.OpenUrl",
                        "title": "View Release",
                        "url": url
                    }]
                }));
            }
            Ok(json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "content": {
                        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                        "type": "AdaptiveCard",
                        "version": "1.4",
                        "body": body
                    }
                }]
            }))
        }
        "mattermost" => {
            let mut obj = serde_json::Map::new();
            obj.insert("username".into(), Value::String("vpack".into()));
            obj.insert("text".into(), Value::String(full_text));
            if let Some(ch) = &channel.channel {
                obj.insert("channel".into(), Value::String(ch.clone()));
            }
            Ok(Value::Object(obj))
        }
        "mastodon" => Ok(json!({
            "status": full_text,
            "visibility": "public"
        })),
        "bluesky" => Ok(json!({
            "collection": "app.bsky.feed.post",
            "record": {
                "$type": "app.bsky.feed.post",
                "text": full_text
            }
        })),
        "telegram" => {
            let chat_id = channel
                .chat_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::Invalid("telegram requires chat_id".into()))?;
            Ok(json!({
                "chat_id": chat_id,
                "text": full_text,
                "parse_mode": "Markdown"
            }))
        }
        "webhook" => Ok(json!({
            "project": announcement.project,
            "version": announcement.version,
            "tag": announcement.tag,
            "title": announcement.title,
            "message": announcement.message,
            "releaseUrl": announcement.release_url
        })),
        other => Err(Error::Invalid(format!(
            "unsupported notification provider `{other}`"
        ))),
    }
}

/// Prepares or sends a single channel notification.
///
/// When `dry_run` is `true`, no environment secrets are read and no HTTP requests are sent.
///
/// # Errors
/// Returns an error if validation fails, a required env secret is missing, or HTTP delivery fails.
pub fn deliver(
    announcement: &Announcement,
    channel: &Channel,
    dry_run: bool,
) -> Result<DeliveryReport, Error> {
    let payload = build_payload(announcement, channel)?;
    let target = redacted_target(channel)?;
    if dry_run {
        return Ok(DeliveryReport {
            provider: channel.provider.clone(),
            dry_run: true,
            target,
            payload,
            status: None,
        });
    }

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let status = match channel.provider.as_str() {
        "slack" | "discord" | "teams" | "mattermost" | "webhook" => {
            let env_name = channel
                .webhook_url_env
                .as_deref()
                .ok_or_else(|| Error::Invalid("provider requires webhook_url_env".into()))?;
            let url = read_https_env(env_name)?;
            post_json(&agent, &channel.provider, &url, None, &payload)?
        }
        "mastodon" => {
            let base = channel
                .endpoint
                .as_deref()
                .filter(|s| s.starts_with("https://"))
                .ok_or_else(|| Error::Invalid("mastodon requires https:// endpoint".into()))?;
            let token = read_secret_env(
                channel
                    .token_env
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("mastodon requires token_env".into()))?,
            )?;
            let url = format!("{}/api/v1/statuses", base.trim_end_matches('/'));
            post_json(&agent, "mastodon", &url, Some(&token), &payload)?
        }
        "telegram" => {
            let token = read_secret_env(
                channel
                    .token_env
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("telegram requires token_env".into()))?,
            )?;
            let url = format!("https://api.telegram.org/bot{token}/sendMessage");
            post_json(&agent, "telegram", &url, None, &payload)?
        }
        "bluesky" => {
            let base = channel.endpoint.as_deref().unwrap_or("https://bsky.social");
            if !base.starts_with("https://") {
                return Err(Error::Invalid("bluesky endpoint must use https://".into()));
            }
            let handle = channel
                .channel
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::Invalid("bluesky requires channel (handle/DID)".into()))?;
            let token = read_secret_env(
                channel
                    .token_env
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("bluesky requires token_env".into()))?,
            )?;
            let mut body = payload.clone();
            body["repo"] = Value::String(handle.to_owned());
            let url = format!(
                "{}/xrpc/com.atproto.repo.createRecord",
                base.trim_end_matches('/')
            );
            post_json(&agent, "bluesky", &url, Some(&token), &body)?
        }
        other => {
            return Err(Error::Invalid(format!(
                "unsupported notification provider `{other}`"
            )));
        }
    };

    Ok(DeliveryReport {
        provider: channel.provider.clone(),
        dry_run: false,
        target,
        payload,
        status: Some(status),
    })
}

fn post_json(
    agent: &ureq::Agent,
    provider: &str,
    url: &str,
    bearer_token: Option<&str>,
    payload: &Value,
) -> Result<u16, Error> {
    let mut req = agent.post(url).set("Content-Type", "application/json").set(
        "User-Agent",
        concat!("vpack-notify/", env!("CARGO_PKG_VERSION")),
    );
    if let Some(tok) = bearer_token {
        req = req.set("Authorization", &format!("Bearer {tok}"));
    }
    let body = serde_json::to_string(payload)
        .map_err(|e| Error::Invalid(format!("cannot serialize payload: {e}")))?;
    match req.send_string(&body) {
        Ok(resp) => Ok(resp.status()),
        Err(ureq::Error::Status(code, _)) => Err(Error::Delivery {
            provider: provider.to_owned(),
            reason: format!("HTTP {code}"),
        }),
        Err(ureq::Error::Transport(_)) => Err(Error::Delivery {
            provider: provider.to_owned(),
            reason: "network transport error".into(),
        }),
    }
}

fn redacted_target(channel: &Channel) -> Result<String, Error> {
    match channel.provider.as_str() {
        "slack" | "discord" | "teams" | "mattermost" | "webhook" => {
            let env_name = channel
                .webhook_url_env
                .as_deref()
                .filter(|s| valid_env_name(s))
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} requires a valid webhook_url_env variable name",
                        channel.provider
                    ))
                })?;
            Ok(format!("env:{env_name}"))
        }
        "mastodon" | "bluesky" | "telegram" => {
            let env_name = channel
                .token_env
                .as_deref()
                .filter(|s| valid_env_name(s))
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{} requires a valid token_env variable name",
                        channel.provider
                    ))
                })?;
            let host = channel
                .endpoint
                .as_deref()
                .unwrap_or(if channel.provider == "telegram" {
                    "https://api.telegram.org"
                } else {
                    "https://bsky.social"
                });
            Ok(format!("{host} (auth=env:{env_name})"))
        }
        other => Err(Error::Invalid(format!(
            "unsupported notification provider `{other}`"
        ))),
    }
}

fn read_secret_env(name: &str) -> Result<String, Error> {
    if !valid_env_name(name) {
        return Err(Error::Invalid(format!("invalid env var name `{name}`")));
    }
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Error::MissingEnv(name.to_owned()))
}

fn read_https_env(name: &str) -> Result<String, Error> {
    let url = read_secret_env(name)?;
    if !url.starts_with("https://") {
        return Err(Error::Invalid(format!(
            "webhook URL from `{name}` must start with https://"
        )));
    }
    Ok(url)
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn format_text(a: &Announcement) -> String {
    let mut out = String::new();
    if !a.title.is_empty() {
        out.push_str(&a.title);
    }
    if !a.message.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&a.message);
    }
    if let Some(url) = &a.release_url
        && !url.is_empty()
    {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(url);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_builds_payloads_for_all_eight_providers_without_secrets() {
        let announcement = Announcement {
            project: "vaelpack".into(),
            version: "1.0.0".into(),
            tag: "v1.0.0".into(),
            title: "vaelpack v1.0.0 released".into(),
            message: "Now with first-class vpack.ts configs!".into(),
            release_url: Some("https://github.com/neotales/vaelpack/releases/tag/v1.0.0".into()),
            channels: vec![],
        };
        let channels = vec![
            Channel {
                provider: "slack".into(),
                webhook_url_env: Some("SLACK_WEBHOOK".into()),
                token_env: None,
                endpoint: None,
                channel: None,
                chat_id: None,
            },
            Channel {
                provider: "discord".into(),
                webhook_url_env: Some("DISCORD_WEBHOOK".into()),
                token_env: None,
                endpoint: None,
                channel: None,
                chat_id: None,
            },
            Channel {
                provider: "teams".into(),
                webhook_url_env: Some("TEAMS_WEBHOOK".into()),
                token_env: None,
                endpoint: None,
                channel: None,
                chat_id: None,
            },
            Channel {
                provider: "mattermost".into(),
                webhook_url_env: Some("MM_WEBHOOK".into()),
                token_env: None,
                endpoint: None,
                channel: Some("releases".into()),
                chat_id: None,
            },
            Channel {
                provider: "mastodon".into(),
                webhook_url_env: None,
                token_env: Some("MASTODON_TOKEN".into()),
                endpoint: Some("https://mastodon.social".into()),
                channel: None,
                chat_id: None,
            },
            Channel {
                provider: "bluesky".into(),
                webhook_url_env: None,
                token_env: Some("BSKY_TOKEN".into()),
                endpoint: None,
                channel: Some("neotales.bsky.social".into()),
                chat_id: None,
            },
            Channel {
                provider: "telegram".into(),
                webhook_url_env: None,
                token_env: Some("TG_TOKEN".into()),
                endpoint: None,
                channel: None,
                chat_id: Some("@releases".into()),
            },
            Channel {
                provider: "webhook".into(),
                webhook_url_env: Some("CUSTOM_WEBHOOK".into()),
                token_env: None,
                endpoint: None,
                channel: None,
                chat_id: None,
            },
        ];

        assert_eq!(channels.len(), PROVIDERS.len());
        for ch in &channels {
            let report = deliver(&announcement, ch, true).unwrap();
            assert!(report.dry_run);
            assert_eq!(report.provider, ch.provider);
            assert!(report.status.is_none());
        }
    }
}
