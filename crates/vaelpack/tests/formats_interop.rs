//! Real-tool format verification: OCI (`skopeo`/`podman`), RPM
//! (`rpm2cpio`/`cpio` plus the Rust `rpm` parser), and layout/contract
//! checks for the remaining package formats from one `vpack.ts` release.

#![cfg(feature = "quickjs")]

use sha1::{Digest as _, Sha1};
use std::{
    collections::BTreeMap,
    fs,
    io::Read as _,
    path::{Path, PathBuf},
    process::Command,
};
#[cfg(target_os = "linux")]
use std::{io::Write as _, process::Stdio};

/// RFC 4122 DNS namespace UUID bytes.
const DNS_NAMESPACE: [u8; 16] = [
    0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
];

fn run_vpack(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("vpack binary must run")
}

#[cfg(target_os = "linux")]
fn tool_on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let candidate = dir.join(name);
            candidate.is_file()
        })
    })
}

fn tar_entries(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = tar::Archive::new(data);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    entries
}

fn gz_tar_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let decoder = flate2::read::GzDecoder::new(fs::File::open(path).unwrap());
    let mut archive = tar::Archive::new(decoder);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    entries
}

fn zip_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        entries.insert(name, bytes);
    }
    entries
}

struct OciImage {
    platform: serde_json::Value,
    config: serde_json::Value,
}

fn read_oci(path: &Path) -> OciImage {
    let entries = tar_entries(&fs::read(path).unwrap());
    let index: serde_json::Value = serde_json::from_slice(&entries["index.json"]).unwrap();
    let manifest_entry = &index["manifests"][0];
    let manifest_digest = manifest_entry["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&entries[&format!("blobs/sha256/{manifest_digest}")]).unwrap();
    let config_digest = manifest["config"]["digest"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    let config: serde_json::Value =
        serde_json::from_slice(&entries[&format!("blobs/sha256/{config_digest}")]).unwrap();
    OciImage {
        platform: manifest_entry["platform"].clone(),
        config,
    }
}

#[cfg(target_os = "linux")]
struct ImageCleanup(Vec<String>);

#[cfg(target_os = "linux")]
impl Drop for ImageCleanup {
    fn drop(&mut self) {
        for image in &self.0 {
            let _ = Command::new("podman")
                .args(["rmi", "-f", image])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn oci_matrix_dist() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let build = root.join("build");
    fs::create_dir_all(&build).unwrap();
    // Matrix placeholders render normalized vael arches (arm32 -> arm, amd32 -> x86).
    for arch in ["amd64", "arm64", "arm", "x86"] {
        fs::write(build.join(format!("demo-linux-{arch}")), b"demo-binary").unwrap();
    }
    fs::write(
        root.join("vpack.ts"),
        r#"
export default defineConfig({
  project: { name: "demo", version: "1.0.0" },
  targets: [
    { os: "linux", arch: "amd64" },
    { os: "linux", arch: "arm64" },
    { os: "linux", arch: "arm32" },
    { os: "linux", arch: "amd32" },
  ],
  artifacts: [{ id: "demo", path: "build/demo-{os}-{arch}", matrix: true }],
  packages: [{
    format: "oci",
    artifacts: ["demo"],
    docker: {
      image: "ghcr.io/neotales/demo",
      tags: ["1.0.0"],
      mode: "oci",
      entrypoint: ["/usr/local/bin/demo"],
      env: { APP_ENV: "prod" },
      labels: { "org.example.marker": "yes" },
    },
  }],
  checksums: { algorithms: ["sha256"] },
});
"#,
    )
    .unwrap();

    let out = run_vpack(root, &["package"]);
    assert!(
        out.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dist = root.join("dist");
    (dir, dist)
}

#[test]
fn oci_matrix_platforms_inspect_pure_rust() {
    let (_dir, dist) = oci_matrix_dist();
    let expected = [
        ("amd64", "amd64", None),
        ("arm64", "arm64", None),
        ("arm", "arm", Some("v7")),
        ("x86", "386", None),
    ];
    for (file_arch, oci_arch, variant) in expected {
        let path = dist.join(format!("demo-1.0.0-linux-{file_arch}.oci.tar"));
        assert!(path.is_file(), "missing {}", path.display());
        let image = read_oci(&path);
        assert_eq!(image.platform["architecture"], oci_arch, "{path:?}");
        assert_eq!(image.platform["os"], "linux");
        assert_eq!(image.config["architecture"], oci_arch, "{path:?}");
        if let Some(v) = variant {
            assert_eq!(image.platform["variant"], v, "{path:?}");
            assert_eq!(image.config["variant"], v, "{path:?}");
        } else {
            assert!(image.platform.get("variant").is_none(), "{path:?}");
            assert!(image.config.get("variant").is_none(), "{path:?}");
        }
        assert_eq!(
            image.config["config"]["Entrypoint"][0],
            "/usr/local/bin/demo"
        );
        assert_eq!(
            image.config["config"]["Labels"]["org.example.marker"],
            "yes"
        );
        assert_eq!(image.config["config"]["Env"][0], "APP_ENV=prod");
    }
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::too_many_lines)]
fn oci_matrix_skopeo_and_podman_verify_real_architectures() {
    let (_dir, dist) = oci_matrix_dist();
    // Real skopeo verification (present on this host; fail loudly if absent
    // on Linux x86_64 rather than silently skipping).
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert!(
            tool_on_path("skopeo"),
            "skopeo is required on Linux x86_64 for OCI verification"
        );
    }
    if tool_on_path("skopeo") {
        let amd64_tar = dist.join("demo-1.0.0-linux-amd64.oci.tar");
        let source = format!("oci-archive:{}", amd64_tar.display());
        let raw = Command::new("skopeo")
            .args(["inspect", "--raw", &source])
            .output()
            .unwrap();
        assert!(
            raw.status.success(),
            "skopeo --raw failed: {}",
            String::from_utf8_lossy(&raw.stderr)
        );
        let raw_json: serde_json::Value = serde_json::from_slice(&raw.stdout).unwrap();
        assert_eq!(raw_json["schemaVersion"], 2);
        assert!(
            raw_json["config"]["digest"]
                .as_str()
                .unwrap()
                .starts_with("sha256:")
        );

        let inspected = Command::new("skopeo")
            .args(["inspect", &source])
            .output()
            .unwrap();
        assert!(
            inspected.status.success(),
            "skopeo inspect failed: {}",
            String::from_utf8_lossy(&inspected.stderr)
        );
        let info: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
        assert_eq!(info["Architecture"], "amd64");
        assert_eq!(info["Os"], "linux");
        assert_eq!(info["Labels"]["org.example.marker"], "yes");
        assert!(
            info["Env"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "APP_ENV=prod")
        );

        // arm32 -> arm/v7 through the tagged reference form as well.
        let arm_tar = dist.join("demo-1.0.0-linux-arm.oci.tar");
        let arm_source = format!(
            "oci-archive:{}:ghcr.io/neotales/demo:1.0.0",
            arm_tar.display()
        );
        let arm_info = Command::new("skopeo")
            .args(["inspect", &arm_source])
            .output()
            .unwrap();
        assert!(
            arm_info.status.success(),
            "skopeo arm inspect failed: {}",
            String::from_utf8_lossy(&arm_info.stderr)
        );
        let arm_json: serde_json::Value = serde_json::from_slice(&arm_info.stdout).unwrap();
        assert_eq!(arm_json["Architecture"], "arm");
    }

    // Real podman ingestion when available; loaded image is always removed.
    if tool_on_path("podman") {
        let amd64_tar = dist.join("demo-1.0.0-linux-amd64.oci.tar");
        let image_ref = "ghcr.io/neotales/demo:1.0.0";
        let cleanup = ImageCleanup(vec![image_ref.to_owned()]);
        let loaded = Command::new("podman")
            .args(["load", "-i"])
            .arg(&amd64_tar)
            .output()
            .unwrap();
        assert!(
            loaded.status.success(),
            "podman load failed: {}",
            String::from_utf8_lossy(&loaded.stderr)
        );
        let inspected = Command::new("podman")
            .args(["inspect", image_ref])
            .output()
            .unwrap();
        assert!(
            inspected.status.success(),
            "podman inspect failed: {}",
            String::from_utf8_lossy(&inspected.stderr)
        );
        let info: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
        assert_eq!(info[0]["Architecture"], "amd64");
        assert_eq!(info[0]["Os"], "linux");
        assert_eq!(info[0]["Config"]["Labels"]["org.example.marker"], "yes");
        assert_eq!(info[0]["Config"]["Entrypoint"][0], "/usr/local/bin/demo");
        drop(cleanup);
        let images = Command::new("podman")
            .args(["images", "--format", "{{.Repository}}:{{.Tag}}", image_ref])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&images.stdout).trim().is_empty(),
            "loaded image must be cleaned up"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
#[allow(clippy::too_many_lines)]
fn docker_buildx_scratch_image_platform_interop() {
    // Required mode (workstation pre-push/release gate and the opt-in
    // `require_docker_buildx` CI lane): see eng/README.md. The self-hosted
    // linux-amd64 runner does not support nested containers, so default CI
    // cannot require a Docker daemon unconditionally; when this flag is
    // set, a missing docker/buildx/daemon must fail loudly, never skip.
    let require_buildx = std::env::var("VPACK_REQUIRE_DOCKER_BUILDX")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !tool_on_path("docker") {
        assert!(
            !require_buildx,
            "VPACK_REQUIRE_DOCKER_BUILDX=1 but `docker` is not on PATH; \
             refusing to skip the required buildx interop test"
        );
        return;
    }
    // Detect headless/no-daemon environments up front only. Once a daemon
    // and buildx are present, every packaging failure below is asserted
    // unconditionally -- never swallowed.
    let info = Command::new("docker").args(["info"]).output();
    let daemon_ok = info.as_ref().is_ok_and(|o| o.status.success());
    if !daemon_ok {
        if require_buildx {
            match &info {
                Ok(out) => panic!(
                    "VPACK_REQUIRE_DOCKER_BUILDX=1 but `docker info` failed \
                     (status: {}):\nstdout: {}\nstderr: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
                Err(err) => panic!(
                    "VPACK_REQUIRE_DOCKER_BUILDX=1 but `docker info` could \
                     not run: {err}"
                ),
            }
        }
        return;
    }
    let buildx = Command::new("docker").args(["buildx", "version"]).output();
    let buildx_ok = buildx.as_ref().is_ok_and(|o| o.status.success());
    if !buildx_ok {
        if require_buildx {
            match &buildx {
                Ok(out) => panic!(
                    "VPACK_REQUIRE_DOCKER_BUILDX=1 but `docker buildx \
                     version` failed (status: {}):\nstdout: {}\nstderr: {}",
                    out.status,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
                Err(err) => panic!(
                    "VPACK_REQUIRE_DOCKER_BUILDX=1 but `docker buildx \
                     version` could not run: {err}"
                ),
            }
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Non-host targets only: linux/arm/v7 (arm32) and linux/arm64. FROM
    // scratch + COPY needs zero QEMU emulation and zero network.
    let build = root.join("build");
    fs::create_dir_all(&build).unwrap();
    fs::write(build.join("demo-linux-arm"), b"demo-binary-arm").unwrap();
    fs::write(build.join("demo-linux-arm64"), b"demo-binary-arm64").unwrap();
    fs::write(
        root.join("vpack.ts"),
        r#"
export default defineConfig({
  project: { name: "demo", version: "1.0.0" },
  targets: [
    { os: "linux", arch: "arm32" },
    { os: "linux", arch: "arm64" },
  ],
  artifacts: [{ id: "demo", path: "build/demo-{os}-{arch}", matrix: true }],
  packages: [{
    format: "docker",
    artifacts: ["demo"],
    docker: {
      image: "example/demo",
      tags: ["1.0.0"],
      mode: "buildx",
      baseImage: "scratch",
    },
  }],
});
"#,
    )
    .unwrap();
    let out = run_vpack(root, &["package"]);
    assert!(
        out.status.success(),
        "buildx package failed with a daemon present:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let dist = root.join("dist");
    let mut candidates: Vec<PathBuf> = fs::read_dir(&dist)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "tar"))
        .collect();
    candidates.sort();
    assert_eq!(candidates.len(), 2, "buildx dist: {candidates:?}");
    // (file suffix, expected architecture, expected variant)
    let expected = [("arm", "arm", Some("v7")), ("arm64", "arm64", None)];
    for (suffix, want_arch, want_variant) in expected {
        let path = candidates
            .iter()
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains(&format!("linux-{suffix}"))
            })
            .unwrap_or_else(|| panic!("no buildx output for linux-{suffix}: {candidates:?}"));
        let image = read_oci(path);
        assert_eq!(image.platform["architecture"], want_arch, "{path:?}");
        assert_eq!(image.platform["os"], "linux", "{path:?}");
        assert_eq!(image.config["architecture"], want_arch, "{path:?}");
        assert_eq!(image.config["os"], "linux", "{path:?}");
        if let Some(variant) = want_variant {
            assert_eq!(image.platform["variant"], variant, "{path:?}");
            assert_eq!(image.config["variant"], variant, "{path:?}");
        }
        if tool_on_path("skopeo") {
            let source = format!("oci-archive:{}", path.display());
            let inspected = Command::new("skopeo")
                .args(["inspect", &source])
                .output()
                .unwrap();
            assert!(
                inspected.status.success(),
                "skopeo inspect buildx output failed: {}",
                String::from_utf8_lossy(&inspected.stderr)
            );
            let info: serde_json::Value = serde_json::from_slice(&inspected.stdout).unwrap();
            assert_eq!(info["Architecture"], want_arch, "{path:?}");
            assert_eq!(info["Os"], "linux", "{path:?}");
            if let Some(variant) = want_variant {
                // skopeo may omit Variant in inspect output; the OCI
                // platform/config variant is asserted unconditionally above.
                if let Some(seen) = info["Variant"].as_str().filter(|v| !v.is_empty()) {
                    assert_eq!(seen, variant, "{path:?}");
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn dockerfile_injection_is_rejected_before_writes() {
    let cases: &[(&str, &str)] = &[
        (
            "baseImage",
            "docker: { image: \"example/app\", mode: \"dockerfile\", baseImage: \"scratch\\nRUN evil\" }",
        ),
        (
            "workdir",
            "docker: { image: \"example/app\", mode: \"dockerfile\", workdir: \"/app\\r\\nRUN evil\" }",
        ),
        (
            "env",
            "docker: { image: \"example/app\", mode: \"dockerfile\", env: { K: \"v\\nRUN evil\" } }",
        ),
        (
            "labels",
            "docker: { image: \"example/app\", mode: \"dockerfile\", labels: { \"k\\n\": \"v\" } }",
        ),
    ];
    for (field, docker) in cases {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("demo"), b"binary").unwrap();
        fs::write(
            root.join("vpack.ts"),
            format!(
                r#"
export default defineConfig({{
  project: {{ name: "demo", version: "1.0.0" }},
  artifacts: [{{ id: "demo", path: "demo" }}],
  packages: [{{ format: "docker", artifacts: ["demo"], {docker} }}],
}});
"#
            ),
        )
        .unwrap();
        let out = run_vpack(root, &["package"]);
        assert!(
            !out.status.success(),
            "{field} injection must fail: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            !root.join("dist/demo-1.0.0.Dockerfile").exists(),
            "{field} injection must not write a Dockerfile"
        );
    }
}

#[cfg(target_os = "linux")]
fn assert_rpm2cpio(path: &Path, payload: &[u8]) {
    if !tool_on_path("rpm2cpio") || !tool_on_path("cpio") {
        return;
    }
    let extracted = Command::new("rpm2cpio")
        .arg(path)
        .output()
        .expect("rpm2cpio must run");
    assert!(
        extracted.status.success(),
        "rpm2cpio failed: {}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    let mut lister = Command::new("cpio")
        .args(["-t", "--quiet"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    lister
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&extracted.stdout)
        .unwrap();
    let listing = lister.wait_with_output().unwrap();
    assert!(listing.status.success(), "cpio -t failed");
    let listing = String::from_utf8_lossy(&listing.stdout).into_owned();
    assert!(
        listing.contains("usr/bin/demo"),
        "cpio listing missing payload: {listing}"
    );

    let dir = tempfile::tempdir().unwrap();
    let mut extractor = Command::new("cpio")
        .args(["-id", "--quiet"])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    extractor
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&extracted.stdout)
        .unwrap();
    let done = extractor.wait_with_output().unwrap();
    assert!(done.status.success(), "cpio -id failed");
    let candidates = [
        dir.path().join("usr/bin/demo"),
        dir.path().join("usr/bin/demo-linux-amd64"),
    ];
    let found = candidates
        .iter()
        .find_map(|p| fs::read(p).ok())
        .expect("extracted payload");
    assert_eq!(found, payload);
}

#[test]
#[allow(clippy::too_many_lines)]
fn multi_format_release_layouts_and_real_rpm_tools() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let payload: &[u8] = b"\x7fELF-demo-payload";
    fs::write(root.join("demo"), payload).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(root.join("demo"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(root.join("demo.exe"), b"MZ-demo-payload").unwrap();
    // Matrix artifacts for the non-host target linux/x86_64 (display arch
    // amd64): required so this test passes identically on Linux, macOS and
    // Windows hosts instead of failing with "non-host targets require
    // matrix artifacts".
    let build = root.join("build");
    fs::create_dir_all(&build).unwrap();
    fs::write(build.join("demo-linux-amd64"), payload).unwrap();
    fs::write(build.join("demo-linux-amd64.exe"), b"MZ-demo-payload").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(
            build.join("demo-linux-amd64"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    fs::write(root.join("postinstall.sh"), "#!/bin/sh\nexit 0\n").unwrap();
    let sha = "a".repeat(64);
    // demo/win are the matrix artifacts for the linux/x86_64 target. The
    // native duplicates back the formats that do not support matrix
    // packages (msi/choco/msix/flatpak), which reject matrix artifacts.
    // vaelpack intentionally rejects packaging Unix npm executables on
    // Windows, so the npm package entry is only generated on Unix hosts;
    // every other format below runs on all OSes.
    let mut config = r#"
export default defineConfig({
  project: { name: "demo", version: "1.0.0", license: "MIT" },
  targets: [{ os: "linux", arch: "x86_64" }],
  artifacts: [
    { id: "demo", path: "build/demo-{os}-{arch}", matrix: true, npmOs: "linux", npmCpu: "x64", debArchitecture: "amd64", rpmArchitecture: "x86_64", pacmanArchitecture: "x86_64", debArchitectures: { "linux-amd64": "amd64" }, rpmArchitectures: { "linux-amd64": "x86_64" }, pacmanArchitectures: { "linux-amd64": "x86_64" }, npmPlatforms: { "linux-amd64": { os: "linux", cpu: "x64" } } },
    { id: "win", path: "build/demo-{os}-{arch}.exe", matrix: true },
    { id: "demo-native", path: "demo" },
    { id: "win-native", path: "demo.exe" },
  ],
  packages: [
    { format: "tar.gz", artifacts: ["demo"] },
    { format: "zip", artifacts: ["demo"] },
    { format: "deb", artifacts: ["demo"], deb: { architectures: { "linux-amd64": "amd64" }, architecture: "amd64", maintainer: "Neotales <release@example.org>", description: "Demo CLI" } },
    { format: "rpm", artifacts: ["demo"], rpm: { architectures: { "linux-amd64": "x86_64" }, architecture: "x86_64", release: "1", license: "MIT", summary: "Demo CLI" } },
    { format: "pacman", artifacts: ["demo"], pacman: { architectures: { "linux-amd64": "x86_64" }, architecture: "x86_64", description: "Demo CLI", backend: "native", license: "MIT", url: "https://example.org" } },
    { format: "macos-pkg", artifacts: ["demo"], macosPkg: { identifier: "dev.neotales.demo", installLocation: "/usr/local/bin", minOsVersion: "13.0", hostArchitectures: ["arm64", "x86_64"], postinstall: "postinstall.sh" } },
    { format: "msi", artifacts: ["win-native"], msi: { productName: "Demo", manufacturer: "Neotales", upgradeCode: "11111111-2222-3333-4444-555555555555", architecture: "x64", mode: "wxs" } },
    { format: "choco", artifacts: ["win-native"], choco: { authors: "Neotales", description: "Demo CLI", tags: ["cli"] } },
    { format: "msix", artifacts: ["win-native"], msix: { identityName: "Neotales.Demo", publisher: "CN=Neotales", publisherDisplayName: "Neotales", displayName: "Demo", description: "Demo CLI", architecture: "x64", executable: "demo.exe" } },
    { format: "flatpak", artifacts: ["demo-native"], flatpak: { appId: "org.neotales.Demo", runtime: "org.freedesktop.Platform", runtimeVersion: "24.08", sdk: "org.freedesktop.Sdk", command: "demo", summary: "Demo CLI" } },
    { format: "ports", artifacts: [], ports: { category: "devel", maintainer: "ports@example.org", comment: "Demo CLI tool", description: "Demo CLI packaged with Vaelpack", masterSites: "https://example.org/releases/", license: "MIT", bin: ["demo"] } },
    { format: "cargo-binstall", artifacts: ["demo"], cargoBinstall: { bin: "demo" } },
"#
    .to_owned();
    if cfg!(unix) {
        config.push_str(
            r#"{ format: "npm", artifacts: ["demo"], npm: { platforms: { "linux-amd64": { os: "linux", cpu: "x64" } }, os: "linux", cpu: "x64", bin: "demo" } },
"#,
        );
    }
    config.push_str(
        r#"  ],
  checksums: { algorithms: ["sha256"] },
  sbom: { formats: ["spdx", "cyclonedx"], author: "Neotales" },
});
"#,
    );
    fs::write(root.join("vpack.ts"), config).unwrap();

    let out = run_vpack(root, &["package"]);
    assert!(
        out.status.success(),
        "multi-format package failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dist = root.join("dist");
    let list_dist = |needle: &str| -> PathBuf {
        let mut hits: Vec<PathBuf> = fs::read_dir(&dist)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().contains(needle))
            .collect();
        hits.sort();
        assert_eq!(hits.len(), 1, "expected one {needle} in dist: {hits:?}");
        hits.remove(0)
    };

    // tar.gz / zip payloads
    let tarball = gz_tar_entries(&list_dist("-linux-amd64.tar.gz"));
    assert!(
        tarball.values().any(|v| v == payload),
        "tar.gz payload missing: {:?}",
        tarball.keys().collect::<Vec<_>>()
    );
    let zip = zip_entries(&list_dist(".zip"));
    assert!(zip.values().any(|v| v == payload), "zip payload missing");

    // deb: ar archive containing data.tar.gz with the payload
    let deb_path = list_dist(".deb");
    let deb_bytes = fs::read(&deb_path).unwrap();
    assert!(deb_bytes.starts_with(b"!<arch>\n"));
    let mut deb_tar: Option<Vec<u8>> = None;
    let mut offset = 8usize;
    while offset + 60 <= deb_bytes.len() {
        let header = std::str::from_utf8(&deb_bytes[offset..offset + 60]).unwrap();
        let name = header[..16].trim();
        let size: usize = header[48..58].trim().parse().unwrap();
        let body = &deb_bytes[offset + 60..offset + 60 + size];
        if name.starts_with("data.tar") {
            deb_tar = Some(body.to_vec());
        }
        offset += 60 + size + (size % 2);
    }
    let deb_tar = deb_tar.expect("deb data.tar.* entry");
    // data.tar.gz is gzipped; fall back to entry-key presence on raw bytes.
    let deb_payload_present = {
        let decoder = flate2::read::GzDecoder::new(deb_tar.as_slice());
        let mut archive = tar::Archive::new(decoder);
        let mut found = false;
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            if bytes == payload {
                found = true;
            }
        }
        found
    };
    assert!(deb_payload_present, "deb payload missing");

    // rpm: Rust parser + real rpm2cpio/cpio on Linux
    let rpm_path = list_dist(".rpm");
    let pkg = rpm::Package::open(&rpm_path).unwrap();
    assert_eq!(pkg.metadata.get_name().unwrap(), "demo");
    assert_eq!(pkg.metadata.get_arch().unwrap(), "x86_64");
    let rpm_files: Vec<Vec<u8>> = pkg
        .files()
        .unwrap()
        .map(|f| f.unwrap().content().unwrap().to_vec())
        .collect();
    assert!(
        rpm_files.iter().any(|v| v == payload),
        "rpm payload missing"
    );
    #[cfg(target_os = "linux")]
    assert_rpm2cpio(&rpm_path, payload);

    // pacman native
    let pacman = gz_tar_entries(&list_dist("-1-x86_64.pkg.tar.gz"));
    let pkginfo = String::from_utf8_lossy(&pacman[".PKGINFO"]).into_owned();
    assert!(pkginfo.contains("pkgname = demo"), "{pkginfo}");
    assert!(pkginfo.contains("arch = x86_64"), "{pkginfo}");
    assert!(pacman.values().any(|v| v == payload), "pacman payload");

    // macos-pkg
    let pkg_entries = gz_tar_entries(&list_dist("-linux-amd64.pkg.tar.gz"));
    assert!(!pkg_entries.is_empty(), "macos-pkg tar must not be empty");

    // msi (.wxs) / choco / msix
    let wxs = fs::read_to_string(list_dist(".wxs")).unwrap();
    assert!(wxs.contains("wixtoolset.org/schemas/v4/wxs"), "{wxs}");
    assert!(wxs.contains("demo.exe"), "{wxs}");
    let choco = zip_entries(&list_dist(".nupkg"));
    assert!(choco.keys().any(|k| k.ends_with(".nuspec")), "{choco:?}");
    let nuspec = choco
        .values()
        .find(|v| String::from_utf8_lossy(v).contains("<package"))
        .expect("nuspec");
    assert!(String::from_utf8_lossy(nuspec).contains("demo"));
    assert!(choco.values().any(|v| v == b"MZ-demo-payload"));
    let msix = zip_entries(&list_dist(".msix"));
    let manifest = String::from_utf8_lossy(&msix["AppxManifest.xml"]).into_owned();
    assert!(manifest.contains("demo.exe"), "{manifest}");
    assert!(msix.values().any(|v| v == b"MZ-demo-payload"));

    // flatpak / ports contracts
    let yml = fs::read_to_string(list_dist(".yml")).unwrap();
    assert!(yml.contains("org.neotales.Demo"), "{yml}");
    let desktop = fs::read_to_string(list_dist(".desktop")).unwrap();
    assert!(desktop.contains("Exec=demo"), "{desktop}");
    let metainfo = fs::read_to_string(list_dist(".metainfo.xml")).unwrap();
    assert!(metainfo.contains("org.neotales.Demo"), "{metainfo}");
    let ports = gz_tar_entries(&list_dist("-port.tar.gz"));
    let makefile = String::from_utf8_lossy(&ports["demo/Makefile"]).into_owned();
    assert!(makefile.contains("demo"), "{makefile}");
    assert!(ports.contains_key("demo/distinfo"));

    // Singleton manifest formats (brew/scoop/winget) require their own plan.
    let sha_case = |dir_name: &str, body: &str| -> PathBuf {
        let sub = root.join(dir_name);
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("vpack.ts"), body).unwrap();
        let out = run_vpack(&sub, &["package"]);
        assert!(
            out.status.success(),
            "{dir_name} package failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        sub.join("dist")
    };
    let brew_dist = sha_case(
        "brew-case",
        &format!(
            r#"export default defineConfig({{ project: {{ name: "demo", version: "1.0.0" }}, packages: [{{ format: "brew", artifacts: [], brew: {{ url: "https://example.org/demo.tar.gz", sha256: "{sha}", os: "macos", arch: "arm64", bin: "demo", description: "Demo CLI", homepage: "https://example.org", license: "MIT" }} }}] }});"#
        ),
    );
    let formula = fs::read_to_string(brew_dist.join("demo.rb")).unwrap();
    assert!(
        formula.contains("https://example.org/demo.tar.gz"),
        "{formula}"
    );
    assert!(formula.contains(&sha), "{formula}");
    let scoop_dist = sha_case(
        "scoop-case",
        &format!(
            r#"export default defineConfig({{ project: {{ name: "demo", version: "1.0.0" }}, packages: [{{ format: "scoop", artifacts: [], scoop: {{ url: "https://example.org/demo.zip", sha256: "{sha}", architecture: "64bit", bin: "demo.exe", description: "Demo CLI", homepage: "https://example.org", license: "MIT" }} }}] }});"#
        ),
    );
    let scoop: serde_json::Value =
        serde_json::from_slice(&fs::read(scoop_dist.join("demo.json")).unwrap()).unwrap();
    assert_eq!(
        scoop["architecture"]["64bit"]["url"],
        "https://example.org/demo.zip"
    );
    assert_eq!(scoop["architecture"]["64bit"]["hash"], sha);
    assert_eq!(scoop["architecture"]["64bit"]["bin"], "demo.exe");
    let winget_dist = sha_case(
        "winget-case",
        &format!(
            r#"export default defineConfig({{ project: {{ name: "demo", version: "1.0.0" }}, packages: [{{ format: "winget", artifacts: [], winget: {{ identifier: "Neotales.Demo", locale: "en-US", publisher: "Neotales", name: "Demo", license: "MIT", description: "Demo CLI", url: "https://example.org/demo.msi", sha256: "{sha}", architecture: "x64", installerType: "msi" }} }}] }});"#
        ),
    );
    let winget = fs::read_to_string(winget_dist.join("Neotales.Demo.yaml")).unwrap();
    assert!(winget.contains("Neotales.Demo"), "{winget}");
    assert!(winget.contains(&sha), "{winget}");

    // cargo-binstall tarball
    let binstall = gz_tar_entries(&binstall_tarball(&dist));
    assert!(
        binstall
            .iter()
            .any(|(k, v)| k.ends_with("/demo") && v == payload),
        "binstall entries: {:?}",
        binstall.keys().collect::<Vec<_>>()
    );
    // npm .tgz is only produced on Unix (see config above).
    if cfg!(unix) {
        let npm = gz_tar_entries(&npm_tarball(&dist));
        let pkg_json = npm
            .iter()
            .find(|(k, _)| k.ends_with("package.json"))
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .expect("npm package.json");
        assert!(pkg_json.contains("\"demo\""), "{pkg_json}");
        assert!(npm.values().any(|v| v == payload), "npm payload missing");
    }

    // Deterministic CycloneDX serialNumber across a re-run
    let cdx_path = list_dist(".cdx.json");
    let first: serde_json::Value = serde_json::from_slice(&fs::read(&cdx_path).unwrap()).unwrap();
    let serial = first["serialNumber"].as_str().unwrap().to_owned();
    assert!(serial.starts_with("urn:uuid:"), "{serial}");
    assert_eq!(serial.len(), "urn:uuid:".len() + 36);
    let uuid = &serial["urn:uuid:".len()..];
    assert_eq!(uuid.chars().nth(14), Some('5'));
    assert!("89ab".contains(uuid.chars().nth(19).unwrap()));
    assert!(list_dist(".spdx.json").is_file());

    // Independently recompute the RFC 4122 UUIDv5 serial from the emitted
    // component digests: the same inputs must always yield the same serial.
    {
        let mut files: Vec<(String, String)> = first["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["type"] == "file")
            .map(|c| {
                (
                    c["name"].as_str().unwrap().to_owned(),
                    c["hashes"][0]["content"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        files.sort();
        let mut name = "demo\n1.0.0".to_owned();
        for (file_name, digest) in &files {
            let _ = std::fmt::Write::write_fmt(&mut name, format_args!("\n{file_name}:{digest}"));
        }
        let mut hasher = Sha1::new();
        hasher.update(DNS_NAMESPACE);
        hasher.update(name.as_bytes());
        let digest = hasher.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x50;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let expected = format!(
            "urn:uuid:{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0],
            bytes[1],
            bytes[2],
            bytes[3],
            bytes[4],
            bytes[5],
            bytes[6],
            bytes[7],
            bytes[8],
            bytes[9],
            bytes[10],
            bytes[11],
            bytes[12],
            bytes[13],
            bytes[14],
            bytes[15]
        );
        assert_eq!(
            expected, serial,
            "serialNumber must match recomputed UUIDv5"
        );
    }

    let sums = fs::read_to_string(dist.join("SHA256SUMS")).unwrap();
    for needle in [".deb", ".rpm", ".nupkg", ".msix", ".cdx.json"] {
        assert!(sums.contains(needle), "SHA256SUMS missing {needle}");
    }
}

fn binstall_tarball(dist: &Path) -> PathBuf {
    let mut hits: Vec<PathBuf> = fs::read_dir(dist)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tgz"))
                && name.contains("-v1.0.0")
        })
        .collect();
    hits.sort();
    assert_eq!(hits.len(), 1, "binstall tarballs: {hits:?}");
    hits.remove(0)
}

fn npm_tarball(dist: &Path) -> PathBuf {
    // npm and cargo-binstall both emit .tgz; the npm tarball lacks the
    // v<version> binstall directory marker in its name.
    let mut hits: Vec<PathBuf> = fs::read_dir(dist)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tgz"))
                && !name.contains("-v1.0.0")
        })
        .collect();
    hits.sort();
    assert_eq!(hits.len(), 1, "npm tarballs: {hits:?}");
    hits.remove(0)
}
