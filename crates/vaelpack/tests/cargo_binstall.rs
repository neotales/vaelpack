//! cargo-binstall archive layout behavior.
use std::{
    fmt::Write as _,
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .arg("package")
        .output()
        .unwrap()
}

fn entries(path: &Path) -> Vec<(String, u32, Vec<u8>)> {
    let file = fs::File::open(path).unwrap();
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut files = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mode = entry.header().mode().unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        files.push((name, mode, data));
    }
    files
}

#[test]
fn cargo_binstall_matrix_uses_default_probe_names_and_layout() {
    let targets = [
        ("linux", "x86_64", "x86_64-unknown-linux-gnu", "hello"),
        ("linux", "aarch64", "aarch64-unknown-linux-gnu", "hello"),
        ("windows", "x86_64", "x86_64-pc-windows-msvc", "hello.exe"),
        ("windows", "aarch64", "aarch64-pc-windows-msvc", "hello.exe"),
        ("macos", "x86_64", "x86_64-apple-darwin", "hello"),
        ("macos", "aarch64", "aarch64-apple-darwin", "hello"),
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut config =
        String::from("schema = 1\ndist = 'dist'\n[project]\nname = 'hello'\nversion = '0.1.0'\n");
    for (os, arch, _, _) in targets {
        write!(config, "[[target]]\nos = '{os}'\narch = '{arch}'\n").unwrap();
        fs::create_dir_all(dir.path().join(format!("build/{os}/{arch}"))).unwrap();
        fs::write(
            dir.path().join(format!("build/{os}/{arch}/hello")),
            format!("{os}-{arch} payload"),
        )
        .unwrap();
    }
    config.push_str(
        "[[artifact]]\nid = 'hello'\npath = 'build/{os}/{arch}/hello'\nmatrix = true\n\
         [[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello']\n\
         [package.cargo_binstall]\nbin = 'hello'\n",
    );
    fs::write(dir.path().join("vpack.toml"), config).unwrap();

    let output = run(dir.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    for (os, arch, triple, entry) in targets {
        let archive = dir.path().join(format!("dist/hello-{triple}-v0.1.0.tgz"));
        let files = entries(&archive);
        assert_eq!(files.len(), 1, "{}", archive.display());
        assert_eq!(files[0].0, format!("hello-{triple}-v0.1.0/{entry}"));
        assert_eq!(files[0].1, 0o755, "{}", archive.display());
        assert_eq!(
            files[0].2,
            format!("{os}-{arch} payload").into_bytes(),
            "{}",
            archive.display()
        );
    }
}

#[test]
fn cargo_binstall_invalid_plans_fail_before_side_effects() {
    let base = "schema = 1\ndist = 'dist'\n[project]\nname = 'hello'\nversion = '0.1.0'\n\
                [[artifact]]\nid = 'hello'\npath = 'hello'\n";
    let cases = [
        "[[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello']\n",
        "[[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello']\n\
         [package.cargo_binstall]\nbin = '../hello'\n",
        "[[package]]\nformat = 'tar'\nartifacts = ['hello']\n\
         [package.cargo_binstall]\nbin = 'hello'\n",
        "[[package]]\nformat = 'cargo-binstall'\nartifacts = []\n\
         [package.cargo_binstall]\nbin = 'hello'\n",
    ];
    for extra in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("hello"), b"payload").unwrap();
        fs::write(dir.path().join("vpack.toml"), format!("{base}{extra}")).unwrap();
        let output = run(dir.path());
        assert!(!output.status.success(), "unexpected success for: {extra}");
        assert!(!dir.path().join("dist").exists(), "{extra}");
    }
}

#[test]
fn cargo_binstall_archive_uses_cargo_binary_name_not_artifact_filename() {
    let dir = tempfile::tempdir().unwrap();
    let config = "schema = 1\n[project]\nname = 'hello'\nversion = '0.1.0'\n\
                  [[target]]\nos = 'linux'\narch = 'x86_64'\n\
                  [[artifact]]\nid = 'hello'\npath = 'build/{os}/{arch}/vpack-prebuild'\nmatrix = true\n\
                  [[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello']\n\
                  [package.cargo_binstall]\nbin = 'hello'\n";
    fs::create_dir_all(dir.path().join("build/linux/x86_64")).unwrap();
    fs::write(
        dir.path().join("build/linux/x86_64/vpack-prebuild"),
        b"payload",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config).unwrap();

    let output = run(dir.path());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let archive = dir
        .path()
        .join("dist/hello-x86_64-unknown-linux-gnu-v0.1.0.tgz");
    let files = entries(&archive);
    assert_eq!(files.len(), 1, "{}", archive.display());
    assert_eq!(files[0].0, "hello-x86_64-unknown-linux-gnu-v0.1.0/hello");
    assert_eq!(files[0].2, b"payload");
}

#[test]
fn cargo_binstall_requires_exactly_one_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let config = "schema = 1\n[project]\nname = 'hello'\nversion = '0.1.0'\n\
                  [[artifact]]\nid = 'hello'\npath = 'hello'\n\
                  [[artifact]]\nid = 'other'\npath = 'other'\n\
                  [[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello', 'other']\n\
                  [package.cargo_binstall]\nbin = 'hello'\n";
    fs::write(dir.path().join("hello"), b"payload").unwrap();
    fs::write(dir.path().join("other"), b"payload").unwrap();
    fs::write(dir.path().join("vpack.toml"), config).unwrap();

    let output = run(dir.path());
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("cargo-binstall requires exactly one artifact")
    );
    assert!(!dir.path().join("dist").exists());
}

#[test]
fn cargo_binstall_rejects_windows_bin_with_exe_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let config = "schema = 1\n[project]\nname = 'hello'\nversion = '0.1.0'\n\
                  [[target]]\nos = 'windows'\narch = 'x86_64'\n\
                  [[artifact]]\nid = 'hello'\npath = 'build/{os}/{arch}/hello.exe'\nmatrix = true\n\
                  [[package]]\nformat = 'cargo-binstall'\nartifacts = ['hello']\n\
                  [package.cargo_binstall]\nbin = 'hello.exe'\n";
    fs::create_dir_all(dir.path().join("build/windows/x86_64")).unwrap();
    fs::write(
        dir.path().join("build/windows/x86_64/hello.exe"),
        b"payload",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config).unwrap();
    let output = run(dir.path());
    assert!(!output.status.success());
    assert!(!dir.path().join("dist").exists());
}
