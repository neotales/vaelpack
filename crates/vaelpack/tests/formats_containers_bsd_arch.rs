//! Integration tests for Docker/OCI, `FreeBSD` Ports, Homebrew Cask, and pure-Rust Pacman / `.SRCINFO`.

use flate2::read::GzDecoder;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("vpack binary must run")
}

#[cfg(feature = "quickjs")]
#[test]
#[allow(clippy::too_many_lines)]
fn docker_oci_ports_and_native_pacman_package_from_vpack_ts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("demo"), b"\x7fELF-demo-binary").unwrap();

    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: { name: "demo", version: "3.0.0" },
    artifacts: [
        { id: "demo", path: "demo", pacmanArchitecture: "x86_64" },
    ],
    packages: [
        {
            format: "docker",
            artifacts: ["demo"],
            docker: {
                image: "ghcr.io/neotales/demo",
                tags: ["3.0.0", "latest"],
                mode: "oci",
                expose: [8080],
            },
        },
        {
            format: "oci",
            artifacts: ["demo"],
            nameTemplate: "demo-dockerfile",
            docker: {
                image: "ghcr.io/neotales/demo",
                mode: "dockerfile",
                baseImage: "gcr.io/distroless/static-debian12",
            },
        },
        {
            format: "ports",
            artifacts: [],
            ports: {
                category: "devel",
                maintainer: "ports@example.org",
                comment: "Demo CLI tool",
                description: "Demo CLI packaged with Vaelpack",
                masterSites: "https://example.org/releases/",
                license: "MIT",
                bin: ["demo"],
            },
        },
        {
            format: "pacman",
            artifacts: ["demo"],
            pacman: {
                architecture: "x86_64",
                description: "Demo CLI tool",
                backend: "native",
                license: "MIT",
                url: "https://example.org",
            },
        },
        {
            format: "pacman",
            artifacts: ["demo"],
            pacman: {
                architecture: "x86_64",
                description: "Demo CLI tool",
                backend: "pkgbuild",
                license: "MIT",
                url: "https://example.org",
            },
        },
    ],
    checksums: { algorithms: ["sha256"] },
});
"#,
    )
    .unwrap();

    let out = run(dir.path(), &["package"]);
    assert!(
        out.status.success(),
        "package failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let dist = dir.path().join("dist");

    // OCI Image Layout tarball
    let mut oci_tar = tar::Archive::new(fs::File::open(dist.join("demo-3.0.0.oci.tar")).unwrap());
    let oci_entries: Vec<String> = oci_tar
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(oci_entries.contains(&"oci-layout".to_owned()));
    assert!(oci_entries.contains(&"index.json".to_owned()));

    // Dockerfile
    let df = fs::read_to_string(dist.join("demo-dockerfile")).unwrap();
    assert!(df.contains("FROM gcr.io/distroless/static-debian12"));
    assert!(df.contains("COPY [\"demo\", \"/usr/local/bin/demo\"]"));

    // FreeBSD Ports skeleton
    let mut port_tar = tar::Archive::new(GzDecoder::new(
        fs::File::open(dist.join("demo-3.0.0-port.tar.gz")).unwrap(),
    ));
    let port_entries: Vec<String> = port_tar
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(port_entries.contains(&"demo/Makefile".to_owned()));
    assert!(port_entries.contains(&"demo/distinfo".to_owned()));

    // Native pure-Rust Pacman .pkg.tar.gz (built without makepkg!)
    let mut pkg_tar = tar::Archive::new(GzDecoder::new(
        fs::File::open(dist.join("demo-3.0.0-1-x86_64.pkg.tar.gz")).unwrap(),
    ));
    let pkg_entries: Vec<String> = pkg_tar
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(pkg_entries.contains(&".PKGINFO".to_owned()));
    assert!(pkg_entries.contains(&"usr/bin/demo".to_owned()));

    // AUR PKGBUILD + .SRCINFO
    assert!(dist.join("demo-PKGBUILD").is_file());
    assert!(dist.join("demo.SRCINFO").is_file());
}

#[cfg(feature = "quickjs")]
#[test]
fn brew_cask_emits_valid_cask_ruby_block() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: { name: "vael-gui", version: "1.0.0" },
    packages: [{
        format: "brew",
        artifacts: [],
        brew: {
            kind: "cask",
            app: "VaelGUI.app",
            url: "https://example.org/vael-gui.zip",
            sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            os: "macos",
            arch: "arm64",
            bin: "vael-gui",
            description: "Vael desktop app",
            homepage: "https://example.org",
            license: "MIT",
        },
    }],
});
"#,
    )
    .unwrap();

    let out = run(dir.path(), &["package"]);
    assert!(
        out.status.success(),
        "brew cask failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rb = fs::read_to_string(dir.path().join("dist/vael-gui.rb")).unwrap();
    assert!(rb.contains("cask 'vael-gui' do"));
    assert!(rb.contains("app 'VaelGUI.app'"));
}
