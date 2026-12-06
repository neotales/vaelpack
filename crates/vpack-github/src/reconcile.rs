//! Bounded, read-only discovery of work a draft publisher might perform.
use std::collections::HashSet;

/// A page of records and an opaque continuation supplied by the transport.
pub struct Page<T> {
    /// Records returned on this page.
    pub items: Vec<T>,
    /// Continuation, if another page exists.
    pub next: Option<String>,
}

/// Release information obtained from a trusted transport.
pub struct Release {
    /// Server-assigned identifier.
    pub id: u64,
    /// Exact release tag.
    pub tag: String,
    /// Whether the release is a draft.
    pub draft: bool,
}

/// Asset information obtained from a trusted transport.
pub struct RemoteAsset {
    /// Asset name.
    pub name: String,
    /// Asset state as returned by the server.
    pub state: String,
    /// Byte length.
    pub size: u64,
    /// Server-reported digest, including the `sha256:` prefix.
    pub digest: Option<String>,
}

/// Immutable asset metadata computed from the bytes that would be uploaded.
pub struct Snapshot {
    /// Unique asset name.
    pub name: String,
    /// Byte length.
    pub size: u64,
    /// Lowercase, 64-character SHA-256 digest without a prefix.
    pub sha256: String,
}

/// A deliberately redacted transport failure.
#[derive(Debug)]
pub struct ReadError;

/// Transport-independent, read-only operations. Implementations must authenticate,
/// constrain hosts and redirects, and validate API responses before returning.
/// Implementations MUST bound raw response bytes before decoding or constructing
/// a [`Page`], including on compressed responses after decompression. The
/// limits checked by discovery cannot undo allocations made by a reader.
pub trait Reader {
    /// Checks whether the exact tag already exists.
    ///
    /// # Errors
    /// Returns a redacted error if the read fails.
    fn tag_exists(&mut self, tag: &str) -> Result<bool, ReadError>;
    /// Lists one page of releases.
    ///
    /// # Errors
    /// Returns a redacted error if the read fails.
    fn releases(&mut self, cursor: Option<&str>) -> Result<Page<Release>, ReadError>;
    /// Lists one page of assets for the specified release.
    ///
    /// # Errors
    /// Returns a redacted error if the read fails.
    fn assets(
        &mut self,
        release: u64,
        cursor: Option<&str>,
    ) -> Result<Page<RemoteAsset>, ReadError>;
}

/// Read-only outcome; it does not authorize or perform any mutation.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// No release exists; creation would still require a fresh safety check.
    MissingDraft,
    /// A draft exists. Only the named missing assets could be considered for upload.
    Draft {
        /// Existing draft identifier.
        release: u64,
        /// Indices into the supplied snapshots, in input order.
        missing: Vec<usize>,
    },
}

/// Redacted reconciliation failure; transport details are deliberately discarded.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReconcileError {
    /// Invalid or duplicate input metadata.
    #[error("invalid snapshot metadata")]
    InvalidInput,
    /// The tag is not present.
    #[error("tag does not exist")]
    MissingTag,
    /// A read failed.
    #[error("remote read failed")]
    Read,
    /// Pagination is cyclic or exceeds the bound.
    #[error("invalid or excessive pagination")]
    Pagination,
    /// Multiple releases use the requested tag.
    #[error("multiple matching releases")]
    DuplicateRelease,
    /// A matching release is not a draft.
    #[error("release is not a draft")]
    Published,
    /// A requested asset exists but cannot be safely considered identical.
    #[error("remote asset conflicts with snapshot")]
    AssetConflict,
}

/// Bounds for discovery, applied separately to release and asset listings.
///
/// All lengths are UTF-8 byte lengths. Zero is invalid for every field.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum requests per listing.
    pub max_pages: usize,
    /// Maximum records in one page.
    pub max_records_per_page: usize,
    /// Maximum records across one listing.
    pub max_records: usize,
    /// Maximum bytes in each tag, name, state, or digest.
    pub max_string_bytes: usize,
    /// Maximum bytes in each opaque continuation.
    pub max_cursor_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pages: 100,
            max_records_per_page: 100,
            max_records: 10_000,
            max_string_bytes: 1024,
            max_cursor_bytes: 4096,
        }
    }
}

/// Discovers an existing draft and compares its assets without performing writes.
///
/// `max_pages` applies separately to release and asset listing; other limits
/// use [`Limits::default`]. See [`discover_with_limits`] for customization.
/// Cursor values
/// are opaque: a real transport must never treat them as arbitrary URLs. Results
/// are observations only, not locks; a future writer must handle races and
/// ambiguous write outcomes by re-reading rather than blindly retrying.
///
/// # Errors
/// Returns a redacted error on invalid inputs, incomplete discovery, a published
/// release, or an asset conflict.
pub fn discover<R: Reader>(
    reader: &mut R,
    tag: &str,
    snapshots: &[Snapshot],
    max_pages: usize,
) -> Result<Decision, ReconcileError> {
    discover_with_limits(
        reader,
        tag,
        snapshots,
        Limits {
            max_pages,
            ..Limits::default()
        },
    )
}

/// Discovers a draft using explicit bounds. Each listing has its own record and
/// page budget; snapshot count is also limited by `max_records`. Readers must
/// enforce their own raw response byte limits as described on [`Reader`].
///
/// # Errors
/// Returns a redacted error on invalid limits or inputs, incomplete discovery,
/// a published release, or an asset conflict.
pub fn discover_with_limits<R: Reader>(
    reader: &mut R,
    tag: &str,
    snapshots: &[Snapshot],
    limits: Limits,
) -> Result<Decision, ReconcileError> {
    let mut names = HashSet::new();
    if tag.is_empty()
        || tag.len() > limits.max_string_bytes
        || snapshots.is_empty()
        || snapshots.len() > limits.max_records
        || limits.max_pages == 0
        || limits.max_records_per_page == 0
        || limits.max_records == 0
        || limits.max_string_bytes == 0
        || limits.max_cursor_bytes == 0
        || snapshots.iter().any(|s| {
            s.name.is_empty()
                || s.name.len() > limits.max_string_bytes
                || !names.insert(s.name.as_str())
                || s.sha256.len() != 64
                || !s
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err(ReconcileError::InvalidInput);
    }
    if !reader.tag_exists(tag).map_err(|_| ReconcileError::Read)? {
        return Err(ReconcileError::MissingTag);
    }
    let releases = collect_pages(
        limits,
        |cursor| reader.releases(cursor),
        |r| !r.tag.is_empty() && r.tag.len() <= limits.max_string_bytes,
    )?;
    let mut matching = releases.into_iter().filter(|r| r.tag == tag);
    let Some(release) = matching.next() else {
        return Ok(Decision::MissingDraft);
    };
    if matching.next().is_some() {
        return Err(ReconcileError::DuplicateRelease);
    }
    if !release.draft {
        return Err(ReconcileError::Published);
    }
    let assets = collect_pages(
        limits,
        |cursor| reader.assets(release.id, cursor),
        |a| {
            !a.name.is_empty()
                && a.name.len() <= limits.max_string_bytes
                && !a.state.is_empty()
                && a.state.len() <= limits.max_string_bytes
                && a.digest
                    .as_ref()
                    .is_none_or(|d| d.len() <= limits.max_string_bytes)
        },
    )?;
    let mut missing = Vec::new();
    for (index, snapshot) in snapshots.iter().enumerate() {
        let mut found = assets.iter().filter(|a| a.name == snapshot.name);
        if let Some(asset) = found.next() {
            if found.next().is_some()
                || asset.state != "uploaded"
                || asset.size != snapshot.size
                || asset.digest.as_deref() != Some(format!("sha256:{}", snapshot.sha256).as_str())
            {
                return Err(ReconcileError::AssetConflict);
            }
        } else {
            missing.push(index);
        }
    }
    Ok(Decision::Draft {
        release: release.id,
        missing,
    })
}

fn collect_pages<T>(
    limits: Limits,
    mut read: impl FnMut(Option<&str>) -> Result<Page<T>, ReadError>,
    valid: impl Fn(&T) -> bool,
) -> Result<Vec<T>, ReconcileError> {
    let mut result = Vec::new();
    let mut cursor = None;
    let mut seen = HashSet::new();
    for _ in 0..limits.max_pages {
        let page = read(cursor.as_deref()).map_err(|_| ReconcileError::Read)?;
        if page.items.len() > limits.max_records_per_page
            || page.items.len() > limits.max_records.saturating_sub(result.len())
            || page.items.iter().any(|item| !valid(item))
            || page.next.as_ref().is_some_and(|next| {
                next.is_empty() || next.len() > limits.max_cursor_bytes || seen.contains(next)
            })
        {
            return Err(ReconcileError::Pagination);
        }
        result.extend(page.items);
        match page.next {
            None => return Ok(result),
            Some(next) => {
                seen.insert(next.clone());
                cursor = Some(next);
            }
        }
    }
    Err(ReconcileError::Pagination)
}
