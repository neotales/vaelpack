//! Integration tests for Windows & Linux package formats:
//! `msi`/`wix`, `choco`/`chocolatey`, `msix`/`appx`, `flatpak`, and `remote-ps1`.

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
fn msi_choco_msix_appx_flatpak_and_remote_ps1_package_from_vpack_ts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("myapp.exe"), b"MZ-windows-binary").unwrap();
    fs::write(dir.path().join("myapp"), b"\x7fELF-linux-binary").unwrap();

    fs::write(
        dir.path().join("vpack.ts"),
        r#"
export default defineConfig({
    project: { name: "myapp", version: "1.5.0" },
    artifacts: [
        { id: "win", path: "myapp.exe" },
        { id: "lin", path: "myapp" },
    ],
    packages: [
        {
            format: "msi",
            artifacts: ["win"],
            msi: {
                productName: "My App",
                manufacturer: "Neotales",
                upgradeCode: "11111111-2222-3333-4444-555555555555",
                architecture: "x64",
                addToPath: true,
                mode: "wxs",
            },
        },
        {
            format: "choco",
            artifacts: ["win"],
            choco: {
                authors: "Neotales",
                description: "My App CLI",
                tags: ["cli", "utility"],
            },
        },
        {
            format: "msix",
            artifacts: ["win"],
            msix: {
                identityName: "Neotales.MyApp",
                publisher: "CN=Neotales",
                publisherDisplayName: "Neotales",
                displayName: "My App",
                description: "My App CLI",
                architecture: "x64",
                executable: "myapp.exe",
            },
        },
        {
            format: "appx",
            artifacts: ["win"],
            msix: {
                identityName: "Neotales.MyApp",
                publisher: "CN=Neotales",
                publisherDisplayName: "Neotales",
                displayName: "My App",
                description: "My App CLI",
                architecture: "x64",
                executable: "myapp.exe",
            },
        },
        {
            format: "flatpak",
            artifacts: ["lin"],
            flatpak: {
                appId: "org.neotales.MyApp",
                runtime: "org.freedesktop.Platform",
                runtimeVersion: "24.08",
                sdk: "org.freedesktop.Sdk",
                command: "myapp",
                summary: "My App CLI",
                finishArgs: ["--share=network"],
            },
        },
        {
            format: "remote-ps1",
            artifacts: [],
            remoteInstaller: {
                url: "https://example.org/releases/myapp.exe",
                sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                name: "myapp.exe",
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
    // MSI (WiX v4 .wxs)
    let wxs = fs::read_to_string(dist.join("myapp-1.5.0-x64.wxs")).unwrap();
    assert!(wxs.contains("http://wixtoolset.org/schemas/v4/wxs"));
    assert!(wxs.contains(r#"Name="PATH""#));

    // Chocolatey pure-Rust .nupkg
    let choco_zip = fs::File::open(dist.join("myapp.1.5.0.nupkg")).unwrap();
    let mut choco_archive = zip::ZipArchive::new(choco_zip).unwrap();
    assert!(choco_archive.by_name("myapp.nuspec").is_ok());
    assert!(choco_archive.by_name("tools/chocolateyinstall.ps1").is_ok());
    assert!(choco_archive.by_name("tools/myapp.exe").is_ok());

    // MSIX and AppX OPC ZIP archives
    for ext in ["msix", "appx"] {
        let f = fs::File::open(dist.join(format!("myapp-1.5.0-x64.{ext}"))).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        assert!(z.by_name("AppxManifest.xml").is_ok());
        assert!(z.by_name("myapp.exe").is_ok());
    }

    // Flatpak manifest + desktop + metainfo
    assert!(dist.join("org.neotales.MyApp.yml").is_file());
    assert!(dist.join("org.neotales.MyApp.desktop").is_file());
    assert!(dist.join("org.neotales.MyApp.metainfo.xml").is_file());

    // Remote PowerShell installer
    let ps1 = fs::read_to_string(dist.join("myapp-1.5.0-install.ps1")).unwrap();
    assert!(ps1.contains("Invoke-WebRequest"));
    assert!(ps1.contains("Get-FileHash"));

    // Checksums generated for all outputs
    let sums = fs::read_to_string(dist.join("SHA256SUMS")).unwrap();
    assert!(sums.contains("myapp.1.5.0.nupkg"));
    assert!(sums.contains("myapp-1.5.0-x64.msix"));
    assert!(sums.contains("org.neotales.MyApp.yml"));
}
