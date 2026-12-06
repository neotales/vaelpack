//! Integration tests for read-only release reconciliation.

use vaelpack_github::reconcile::{
    Decision, Page, ReadError, Reader, ReconcileError, Release, RemoteAsset, Snapshot, discover,
};

struct Mock {
    tag: bool,
    draft: bool,
    assets: Vec<RemoteAsset>,
    loop_pages: bool,
    calls: Vec<&'static str>,
}
impl Reader for Mock {
    fn tag_exists(&mut self, _: &str) -> Result<bool, ReadError> {
        self.calls.push("tag");
        Ok(self.tag)
    }
    fn releases(&mut self, cursor: Option<&str>) -> Result<Page<Release>, ReadError> {
        self.calls.push("releases");
        if cursor.is_none() {
            Ok(Page {
                items: vec![],
                next: Some("next".into()),
            })
        } else {
            Ok(Page {
                items: vec![Release {
                    id: 7,
                    tag: "v1".into(),
                    draft: self.draft,
                }],
                next: self.loop_pages.then(|| "next".into()),
            })
        }
    }
    fn assets(&mut self, _: u64, cursor: Option<&str>) -> Result<Page<RemoteAsset>, ReadError> {
        self.calls.push("assets");
        if cursor.is_none() {
            Ok(Page {
                items: vec![],
                next: Some("next".into()),
            })
        } else {
            Ok(Page {
                items: std::mem::take(&mut self.assets),
                next: None,
            })
        }
    }
}
fn mock() -> Mock {
    Mock {
        tag: true,
        draft: true,
        assets: vec![],
        loop_pages: false,
        calls: vec![],
    }
}
fn snapshot() -> Snapshot {
    Snapshot {
        name: "artifact".into(),
        size: 3,
        sha256: "a".repeat(64),
    }
}
fn remote() -> RemoteAsset {
    RemoteAsset {
        name: "artifact".into(),
        state: "uploaded".into(),
        size: 3,
        digest: Some(format!("sha256:{}", "a".repeat(64))),
    }
}

#[test]
fn paginates_and_only_skips_verified_assets() {
    let mut m = mock();
    m.assets.push(remote());
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 3),
        Ok(Decision::Draft {
            release: 7,
            missing: vec![]
        })
    );
    assert_eq!(m.calls, ["tag", "releases", "releases", "assets", "assets"]);
    let mut m = mock();
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 3),
        Ok(Decision::Draft {
            release: 7,
            missing: vec![0]
        })
    );
}

#[test]
fn refuses_unverified_or_duplicate_assets() {
    for asset in [
        RemoteAsset {
            digest: None,
            ..remote()
        },
        RemoteAsset {
            state: "starter".into(),
            ..remote()
        },
        RemoteAsset {
            size: 4,
            ..remote()
        },
        RemoteAsset {
            digest: Some("sha256:wrong".into()),
            ..remote()
        },
    ] {
        let mut m = mock();
        m.assets.push(asset);
        assert_eq!(
            discover(&mut m, "v1", &[snapshot()], 3),
            Err(ReconcileError::AssetConflict)
        );
    }
    let mut m = mock();
    m.assets = vec![remote(), remote()];
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 3),
        Err(ReconcileError::AssetConflict)
    );
}

#[test]
fn fails_closed_on_missing_tag_published_and_cyclic_pages() {
    let mut m = mock();
    m.tag = false;
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 3),
        Err(ReconcileError::MissingTag)
    );
    assert_eq!(m.calls, ["tag"]);
    let mut m = mock();
    m.draft = false;
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 3),
        Err(ReconcileError::Published)
    );
    assert!(!m.calls.contains(&"assets"));
    let mut m = mock();
    m.loop_pages = true;
    assert_eq!(
        discover(&mut m, "v1", &[snapshot()], 4),
        Err(ReconcileError::Pagination)
    );
}

struct Malicious {
    releases: Vec<Page<Release>>,
    assets: Vec<Page<RemoteAsset>>,
    calls: usize,
}
impl Reader for Malicious {
    fn tag_exists(&mut self, _: &str) -> Result<bool, ReadError> {
        Ok(true)
    }
    fn releases(&mut self, _: Option<&str>) -> Result<Page<Release>, ReadError> {
        self.calls += 1;
        Ok(self.releases.remove(0))
    }
    fn assets(&mut self, _: u64, _: Option<&str>) -> Result<Page<RemoteAsset>, ReadError> {
        self.calls += 1;
        Ok(self.assets.remove(0))
    }
}
fn release(tag: &str) -> Release {
    Release {
        id: 1,
        tag: tag.into(),
        draft: true,
    }
}
fn page<T>(items: Vec<T>, next: Option<&str>) -> Page<T> {
    Page {
        items,
        next: next.map(str::to_owned),
    }
}
fn limits() -> vaelpack_github::reconcile::Limits {
    vaelpack_github::reconcile::Limits {
        max_pages: 5,
        max_records_per_page: 2,
        max_records: 3,
        max_string_bytes: 80,
        max_cursor_bytes: 4,
    }
}
#[test]
fn rejects_oversized_pages_records_fields_and_cycles() {
    use vaelpack_github::reconcile::discover_with_limits;
    let cases = vec![
        vec![page(vec![release("v1"), release("x"), release("x")], None)],
        vec![
            page(vec![release("x"), release("x")], Some("a")),
            page(vec![release("x"), release("x")], None),
        ],
        vec![page(vec![release(&"x".repeat(81))], None)],
        vec![page(vec![], Some("12345"))],
        vec![
            page(vec![], Some("a")),
            page(vec![], Some("b")),
            page(vec![], Some("a")),
        ],
    ];
    for releases in cases {
        let mut reader = Malicious {
            releases,
            assets: vec![],
            calls: 0,
        };
        assert_eq!(
            discover_with_limits(&mut reader, "v1", &[snapshot()], limits()),
            Err(ReconcileError::Pagination)
        );
    }
    for asset in [
        RemoteAsset {
            name: "x".repeat(81),
            ..remote()
        },
        RemoteAsset {
            state: "x".repeat(81),
            ..remote()
        },
        RemoteAsset {
            digest: Some("x".repeat(81)),
            ..remote()
        },
    ] {
        let mut reader = Malicious {
            releases: vec![page(vec![release("v1")], None)],
            assets: vec![page(vec![asset], None)],
            calls: 0,
        };
        assert_eq!(
            discover_with_limits(&mut reader, "v1", &[snapshot()], limits()),
            Err(ReconcileError::Pagination)
        );
    }
    let mut reader = Malicious {
        releases: vec![page(vec![release("v1")], None)],
        assets: vec![page(vec![remote(), remote(), remote()], None)],
        calls: 0,
    };
    assert_eq!(
        discover_with_limits(&mut reader, "v1", &[snapshot()], limits()),
        Err(ReconcileError::Pagination)
    );
}
