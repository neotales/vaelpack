//! Multi-forge release publishing (`GitHub`, `GitLab`, `Gitea`, `Forgejo`) over HTTPS (`ureq` + `rustls`).

use serde::Serialize;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::Duration};

/// Supported Git forge release APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    /// GitHub REST API v3.
    GitHub,
    /// GitLab Releases API v4.
    GitLab,
    /// Gitea Releases API v1.
    Gitea,
    /// Forgejo Releases API v1 (Gitea-compatible).
    Forgejo,
}

impl ForgeKind {
    /// Parses a forge name (`github`, `gitlab`, `gitea`, `forgejo`).
    ///
    /// # Errors
    /// Returns an error for unsupported forge names.
    pub fn parse(raw: &str) -> Result<Self, ForgeError> {
        match raw {
            "github" => Ok(Self::GitHub),
            "gitlab" => Ok(Self::GitLab),
            "gitea" => Ok(Self::Gitea),
            "forgejo" => Ok(Self::Forgejo),
            other => Err(ForgeError::Invalid(format!("unsupported forge `{other}`"))),
        }
    }

    /// Default HTTPS API base URL for this forge.
    #[must_use]
    pub const fn default_api_base(self) -> &'static str {
        match self {
            Self::GitHub => "https://api.github.com",
            Self::GitLab => "https://gitlab.com/api/v4",
            Self::Gitea => "https://gitea.com/api/v1",
            Self::Forgejo => "https://codeberg.org/api/v1",
        }
    }
}

/// Request parameters for creating or updating a forge release and uploading assets.
#[derive(Debug, Clone)]
pub struct ForgeReleaseRequest {
    /// Target forge.
    pub forge: ForgeKind,
    /// Optional custom HTTPS API base URL for self-hosted instances.
    pub api_base: Option<String>,
    /// Repository owner / namespace.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Release tag name.
    pub tag: String,
    /// Optional release title (defaults to `tag`).
    pub title: Option<String>,
    /// Optional Markdown release body / changelog.
    pub body: Option<String>,
    /// Create as draft release when supported.
    pub draft: bool,
    /// Mark as prerelease when supported.
    pub prerelease: bool,
    /// Environment variable name holding the API token.
    pub token_env: String,
    /// Files to upload as release assets.
    pub assets: Vec<PathBuf>,
}

/// Serializable dry-run plan or publication receipt for a forge release.
#[derive(Debug, Clone, Serialize)]
pub struct ForgeReleaseResult {
    /// Target forge.
    pub forge: ForgeKind,
    /// Whether this was a dry run.
    pub dry_run: bool,
    /// Release creation API endpoint.
    pub endpoint: String,
    /// Release tag.
    pub tag: String,
    /// Filenames of assets scheduled or uploaded.
    pub assets: Vec<String>,
    /// Optional public release URL returned by the forge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
}

/// Forge publishing errors (never leak token values).
#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    /// Invalid request parameter.
    #[error("{0}")]
    Invalid(String),
    /// Required API token environment variable is unset.
    #[error("missing API token environment variable `{0}`")]
    MissingToken(String),
    /// Asset I/O failure.
    #[error("cannot read release asset {path}: {source}")]
    AssetIo {
        /// Asset path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// HTTP request failure (redacted).
    #[error("forge API request failed: {0}")]
    Http(String),
}

/// Validates and constructs an offline dry-run plan for a forge release.
///
/// # Errors
/// Returns an error if required fields, API base URL, or asset paths are invalid.
pub fn plan_release(req: &ForgeReleaseRequest) -> Result<ForgeReleaseResult, ForgeError> {
    validate_request(req)?;
    let endpoint = release_endpoint(req)?;
    let mut asset_names = Vec::with_capacity(req.assets.len());
    for path in &req.assets {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ForgeError::Invalid("invalid release asset filename".into()))?;
        asset_names.push(name.to_owned());
    }
    Ok(ForgeReleaseResult {
        forge: req.forge,
        dry_run: true,
        endpoint,
        tag: req.tag.clone(),
        assets: asset_names,
        html_url: None,
    })
}

/// Creates a release and uploads assets to the configured forge over HTTPS.
///
/// # Errors
/// Returns an error if validation fails, the token env var is absent, or any HTTP call fails.
#[allow(clippy::too_many_lines)]
pub fn publish_release(req: &ForgeReleaseRequest) -> Result<ForgeReleaseResult, ForgeError> {
    let planned = plan_release(req)?;
    let token = std::env::var(&req.token_env)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| ForgeError::MissingToken(req.token_env.clone()))?;

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        .build();
    let title = req.title.as_deref().unwrap_or(&req.tag);
    let body_text = req.body.as_deref().unwrap_or("");

    let payload = match req.forge {
        ForgeKind::GitHub | ForgeKind::Gitea | ForgeKind::Forgejo => json!({
            "tag_name": req.tag,
            "name": title,
            "body": body_text,
            "draft": req.draft,
            "prerelease": req.prerelease,
        }),
        ForgeKind::GitLab => json!({
            "tag_name": req.tag,
            "name": title,
            "description": body_text,
        }),
    };

    let mut request = agent
        .post(&planned.endpoint)
        .set("Content-Type", "application/json")
        .set("User-Agent", concat!("vpack/", env!("CARGO_PKG_VERSION")));
    request = match req.forge {
        ForgeKind::GitHub => request
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/vnd.github+json")
            .set("X-GitHub-Api-Version", "2022-11-28"),
        ForgeKind::GitLab => request.set("PRIVATE-TOKEN", &token),
        ForgeKind::Gitea | ForgeKind::Forgejo => {
            request.set("Authorization", &format!("token {token}"))
        }
    };

    let resp_json: Value = match request.send_string(
        &serde_json::to_string(&payload).map_err(|e| ForgeError::Invalid(e.to_string()))?,
    ) {
        Ok(resp) => {
            let text = resp
                .into_string()
                .map_err(|e| ForgeError::Http(format!("cannot read response body: {e}")))?;
            serde_json::from_str(&text)
                .map_err(|e| ForgeError::Http(format!("invalid JSON response: {e}")))?
        }
        Err(ureq::Error::Status(code, _)) => {
            return Err(ForgeError::Http(format!(
                "release create returned HTTP {code}"
            )));
        }
        Err(ureq::Error::Transport(_)) => {
            return Err(ForgeError::Http("network transport error".into()));
        }
    };

    let html_url = resp_json
        .get("html_url")
        .or_else(|| resp_json.get("_links").and_then(|l| l.get("self")))
        .and_then(Value::as_str)
        .map(str::to_owned);

    if matches!(req.forge, ForgeKind::GitHub) {
        let upload_base = github_upload_base(&resp_json, req.api_base.as_deref())?;
        for asset in &req.assets {
            let name = asset
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| ForgeError::Invalid("invalid asset name".into()))?;
            let bytes = fs::read(asset).map_err(|source| ForgeError::AssetIo {
                path: asset.clone(),
                source,
            })?;
            let separator = if upload_base.contains('?') { '&' } else { '?' };
            let upload_url = format!("{upload_base}{separator}name={name}");
            let res = agent
                .post(&upload_url)
                .set("Authorization", &format!("Bearer {token}"))
                .set("Content-Type", "application/octet-stream")
                .set("User-Agent", concat!("vpack/", env!("CARGO_PKG_VERSION")))
                .send_bytes(&bytes);
            match res {
                Ok(_) => {}
                Err(ureq::Error::Status(code, _)) => {
                    return Err(ForgeError::Http(format!(
                        "asset upload for {name} returned HTTP {code}"
                    )));
                }
                Err(ureq::Error::Transport(_)) => {
                    return Err(ForgeError::Http(format!(
                        "asset upload transport error for {name}"
                    )));
                }
            }
        }
    }

    Ok(ForgeReleaseResult {
        forge: req.forge,
        dry_run: false,
        endpoint: planned.endpoint,
        tag: planned.tag,
        assets: planned.assets,
        html_url,
    })
}

fn github_upload_base<'a>(
    response: &'a Value,
    api_base: Option<&str>,
) -> Result<&'a str, ForgeError> {
    let upload = response
        .get("upload_url")
        .and_then(Value::as_str)
        .ok_or_else(|| ForgeError::Http("GitHub response omitted upload URL".into()))?;
    let base = upload.split('{').next().unwrap_or(upload);
    let host = |url: &str| {
        url.strip_prefix("https://")
            .and_then(|value| value.split('/').next())
            .map(str::to_ascii_lowercase)
    };
    let upload_host = host(base);
    let api_host = host(api_base.unwrap_or("https://api.github.com"));
    let trusted = match api_host.as_deref() {
        Some("api.github.com") => upload_host.as_deref() == Some("uploads.github.com"),
        Some(host) => upload_host.as_deref() == Some(host),
        None => false,
    };
    if !base.starts_with("https://") || !trusted {
        return Err(ForgeError::Invalid(
            "GitHub upload URL must use HTTPS on the configured API host".into(),
        ));
    }
    Ok(base)
}

fn validate_request(req: &ForgeReleaseRequest) -> Result<(), ForgeError> {
    if req.owner.trim().is_empty() || req.repo.trim().is_empty() || req.tag.trim().is_empty() {
        return Err(ForgeError::Invalid(
            "forge release requires non-empty owner, repo, and tag".into(),
        ));
    }
    if req.token_env.trim().is_empty() {
        return Err(ForgeError::Invalid(
            "forge release requires token_env".into(),
        ));
    }
    if let Some(base) = &req.api_base
        && !base.starts_with("https://")
    {
        return Err(ForgeError::Invalid(
            "custom forge api_base must use https://".into(),
        ));
    }
    Ok(())
}

fn release_endpoint(req: &ForgeReleaseRequest) -> Result<String, ForgeError> {
    let base = req
        .api_base
        .as_deref()
        .unwrap_or_else(|| req.forge.default_api_base())
        .trim_end_matches('/');
    let url = match req.forge {
        ForgeKind::GitHub | ForgeKind::Gitea | ForgeKind::Forgejo => {
            format!("{base}/repos/{}/{}/releases", req.owner, req.repo)
        }
        ForgeKind::GitLab => {
            format!("{base}/projects/{}%2F{}/releases", req.owner, req.repo)
        }
    };
    if !url.starts_with("https://") {
        return Err(ForgeError::Invalid(
            "forge endpoint must use https://".into(),
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_github_gitlab_gitea_and_forgejo_endpoints() {
        for (kind, expected_fragment) in [
            (
                ForgeKind::GitHub,
                "https://api.github.com/repos/neotales/vaelpack/releases",
            ),
            (
                ForgeKind::GitLab,
                "https://gitlab.com/api/v4/projects/neotales%2Fvaelpack/releases",
            ),
            (
                ForgeKind::Gitea,
                "https://gitea.com/api/v1/repos/neotales/vaelpack/releases",
            ),
            (
                ForgeKind::Forgejo,
                "https://codeberg.org/api/v1/repos/neotales/vaelpack/releases",
            ),
        ] {
            let plan = plan_release(&ForgeReleaseRequest {
                forge: kind,
                api_base: None,
                owner: "neotales".into(),
                repo: "vaelpack".into(),
                tag: "v1.0.0".into(),
                title: None,
                body: None,
                draft: false,
                prerelease: false,
                token_env: "FORGE_TOKEN".into(),
                assets: vec![PathBuf::from("dist/app.tar.gz")],
            })
            .unwrap();
            assert_eq!(plan.endpoint, expected_fragment);
            assert!(plan.dry_run);
            assert_eq!(plan.assets, vec!["app.tar.gz"]);
        }
    }

    #[test]
    fn github_upload_url_is_required_https_and_host_scoped() {
        assert!(github_upload_base(&json!({}), None).is_err());
        assert!(
            github_upload_base(
                &json!({"upload_url": "http://uploads.github.com/release{?name,label}"}),
                None
            )
            .is_err()
        );
        assert!(
            github_upload_base(
                &json!({"upload_url": "https://uploads.github.com/release{?name,label}"}),
                None
            )
            .is_ok()
        );
        assert!(
            github_upload_base(
                &json!({"upload_url": "https://attacker.invalid/upload"}),
                Some("https://forge.example/api")
            )
            .is_err()
        );
    }
}
