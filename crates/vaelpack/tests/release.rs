//! End-to-end release behavior.
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}
fn success(dir: &Path, args: &[&str]) -> Output {
    let output = run(dir, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
fn config(extra: &str) -> String {
    format!(
        "schema = 1\ndist = 'dist'\narch_preset = 'rust'\n{extra}\n[project]\nname = 'hello'\nversion = '0.1.0'\n"
    )
}

#[cfg(unix)]
#[test]
fn bash_installers_find_payload_in_directory_ending_with_newline() {
    use std::os::unix::fs::PermissionsExt;

    for matrix in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (extra, payload, script) = if matrix {
            (
                "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[[package]]\nformat='install.sh'\nartifacts=['app']",
                "app-linux-x86_64",
                "hello-0.1.0-linux-x86_64.install.sh",
            )
        } else {
            (
                "[[artifact]]\nid='app'\npath='app'\n[[package]]\nformat='install.sh'\nartifacts=['app']",
                "app",
                "install.sh",
            )
        };
        fs::write(dir.path().join(payload), b"exact payload\n").unwrap();
        fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
        success(dir.path(), &["package"]);
        let dist = dir.path().join("directory ending in newline\n");
        fs::rename(dir.path().join("dist"), &dist).unwrap();
        let prefix = dir.path().join("prefix");
        let output = Command::new("bash")
            .arg(dist.join(script))
            .arg(&prefix)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let installed = prefix.join("bin").join(payload);
        assert_eq!(fs::read(&installed).unwrap(), b"exact payload\n");
        assert_eq!(
            fs::metadata(installed).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
}

#[cfg(unix)]
#[test]
fn installer_matrix_keeps_payloads_separate_and_runs_bash() {
    let dir = tempfile::tempdir().unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[[package]]\nformat='install.sh'\nartifacts=['app']";
    for (arch, contents) in [("x86_64", "first"), ("aarch64", "second")] {
        fs::write(dir.path().join(format!("app-linux-{arch}")), contents).unwrap();
    }
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    for (arch, contents) in [("x86_64", "first"), ("aarch64", "second")] {
        let payload = format!("app-linux-{arch}");
        let script = dir
            .path()
            .join(format!("dist/hello-0.1.0-linux-{arch}.install.sh"));
        assert_eq!(
            fs::read_to_string(dir.path().join("dist").join(&payload)).unwrap(),
            contents
        );
        assert!(fs::read_to_string(&script).unwrap().contains(&payload));
        let prefix = dir.path().join(format!("prefix {arch}"));
        assert!(
            Command::new("bash")
                .arg(script)
                .arg(&prefix)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            fs::read_to_string(prefix.join("bin").join(payload)).unwrap(),
            contents
        );
    }
}

#[test]
fn installer_matrix_powershell_cross_generates_distinct_files() {
    let dir = tempfile::tempdir().unwrap();
    let extra = "[[target]]\nos='windows'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}.exe'\nmatrix=true\n[[package]]\nformat='install.ps1'\nartifacts=['app']";
    for (arch, contents) in [("x86_64", "first"), ("aarch64", "second")] {
        fs::write(dir.path().join(format!("app-windows-{arch}.exe")), contents).unwrap();
    }
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    for (arch, contents) in [("x86_64", "first"), ("aarch64", "second")] {
        let payload = format!("app-windows-{arch}.exe");
        let script = dir
            .path()
            .join(format!("dist/hello-0.1.0-windows-{arch}.install.ps1"));
        assert_eq!(
            fs::read_to_string(dir.path().join("dist").join(&payload)).unwrap(),
            contents
        );
        assert!(
            fs::read_to_string(script)
                .unwrap()
                .contains(&format!("'{payload}'"))
        );
    }
}

#[test]
fn installer_matrix_rejects_unsafe_inputs_before_build() {
    let targets = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n";
    let builder = "[[artifact]]\nid='early'\npath='missing'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
    for (path, format, artifacts) in [
        ("app-{os}-{arch}", "install.ps1", "['app']"),
        ("app-{os}-{arch};bad", "install.sh", "['app']"),
        ("{arch}/app-{os}", "install.sh", "['app']"),
        ("app-{os}-{arch}", "install.sh", "['app','early']"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "{targets}{builder}[[artifact]]\nid='app'\npath='{path}'\nmatrix=true\n[[package]]\nformat='{format}'\nartifacts={artifacts}"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn cc_matrix_reuses_prebuilt_and_rejects_unsafe_builds_before_effects() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = "[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cc'\nsources=['main.c']";
    fs::write(dir.path().join("vpack.toml"), config(prefix)).unwrap();
    fs::write(dir.path().join("app-linux-aarch64"), b"prebuilt").unwrap();
    success(dir.path(), &["build"]);
    fs::remove_file(dir.path().join("app-linux-aarch64")).unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported C matrix target"));
    assert!(!dir.path().join("app-linux-aarch64").exists());
    let earlier = "[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!("{earlier}{prefix}")),
    )
    .unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported C matrix target"));
    assert!(!dir.path().join("marker").exists());

    for source in ["-m32", "@response"] {
        let text = prefix
            .replace("aarch64", "x86_64")
            .replace("main.c", source);
        fs::write(dir.path().join("vpack.toml"), config(&text)).unwrap();
        assert!(!run(dir.path(), &["build"]).status.success());
        assert!(!dir.path().join("app-linux-x86_64").exists());
    }
    let text = prefix
        .replace("aarch64", "x86_64")
        .replace("main.c", "app-linux-x86_64")
        .replace("matrix=true", "matrix=true\nrebuild=true");
    fs::write(dir.path().join("vpack.toml"), config(&text)).unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"source").unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    assert_eq!(
        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
        b"source"
    );
}

#[test]
fn cc_matrix_argv_requires_supported_host() {
    let builder: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"cc","sources":["main.c"]}"#).unwrap();
    let target: vaelpack_plan::Target =
        serde_json::from_str(r#"{"os":"linux","arch":"x86_64"}"#).unwrap();
    let result = vaelpack_plan::builder_argv_for_target(&builder, Path::new("out"), Some(&target));
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert_eq!(
            result.unwrap(),
            [
                "clang",
                "--target=x86_64-unknown-linux-gnu",
                "-O2",
                "-o",
                "out",
                "main.c"
            ]
        );
    } else {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("C matrix builds require a Linux x86-64 host")
        );
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[test]
fn cc_matrix_foreign_host_reuses_prebuilt_and_preflights_builds() {
    let dir = tempfile::tempdir().unwrap();
    let c = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cc'\nsources=['main.c']";
    fs::write(dir.path().join("vpack.toml"), config(c)).unwrap();
    success(dir.path(), &["plan"]);
    fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
    success(dir.path(), &["build"]);
    assert_eq!(
        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
        b"prebuilt"
    );
    fs::remove_file(dir.path().join("app-linux-x86_64")).unwrap();
    let earlier = "[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!("{earlier}{c}")),
    )
    .unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("C matrix builds require a Linux x86-64 host")
    );
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("app-linux-x86_64").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires native clang, linker and readelf"]
fn cc_matrix_native_interoperability() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.c"), "int main(void) { return 0; }\n").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cc'\nsources=['main.c']")).unwrap();
    success(dir.path(), &["build"]);
    let binary = dir.path().join("app-linux-x86_64");
    assert!(Command::new(&binary).status().unwrap().success());
    let output = Command::new("readelf")
        .args(["-h"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success());
    let header = String::from_utf8(output.stdout).unwrap();
    assert!(header.contains("ELF64"));
    assert!(header.contains("Advanced Micro Devices X86-64"));
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[test]
#[ignore = "requires native clang, linker and readelf"]
fn cc_matrix_native_interoperability() {
    panic!("C matrix native interoperability requires a Linux x86-64 host");
}

fn matrix_native_error(diagnostic: &str) -> String {
    if diagnostic == "Debian" {
        "deb matrix package architecture assertion missing".to_owned()
    } else if diagnostic == "RPM" {
        "rpm matrix package architecture assertion missing".to_owned()
    } else if diagnostic == "pacman" {
        "pacman matrix package architecture assertion missing".to_owned()
    } else {
        format!("{diagnostic} packages with matrix artifacts are unsupported")
    }
}

fn brew_config() -> String {
    let host = ["example", "org"].join(".");
    config(&format!(
        "[[package]]\nformat='brew'\nartifacts=[]\n[package.brew]\nurl='https://{host}/hello.tar.gz'\nsha256='{}'\nos='macos'\narch='arm64'\nbin='hello'\ndescription='A tool'\nhomepage='https://{host}'\nlicense='MIT'",
        "a".repeat(64)
    ))
}

#[test]
fn brew_formula_is_local_scoped_and_escaped() {
    let dir = tempfile::tempdir().unwrap();
    let input = brew_config().replace(
        "description='A tool'",
        r#"description="it's #{raise} \\\\ end""#,
    );
    fs::write(dir.path().join("vpack.toml"), input).unwrap();
    success(dir.path(), &["plan"]);
    assert!(!dir.path().join("dist").exists());
    for _ in 0..2 {
        success(dir.path(), &["package"]);
        let formula = fs::read_to_string(dir.path().join("dist/hello.rb")).unwrap();
        assert!(formula.contains("class Hello < Formula"));
        assert!(formula.contains("desc 'it\\'s #{raise} \\\\\\\\ end'"));
        assert!(formula.contains("depends_on :macos"));
        assert!(formula.contains("depends_on arch: :arm64"));
        assert!(formula.contains("bin.install 'hello'"));
    }
}

#[cfg(unix)]
#[test]
fn brew_formula_is_readable_on_creation_and_replacement() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), brew_config()).unwrap();
    let output = dir.path().join("dist/hello.rb");
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o777,
        0o644
    );
    fs::set_permissions(&output, fs::Permissions::from_mode(0o600)).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

// Only fixed diagnostic categories are emitted: captured process output can
// contain paths or secrets even when the test itself supplies no credentials.
fn brew_failure_summary(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reasons = [
        ("wrong formula", "formula name mismatch"),
        ("wrong version", "formula version mismatch"),
        ("wrong description", "formula description mismatch"),
        ("FormulaUnreadableError", "Homebrew rejected the formula"),
        (
            "FormulaClassUnavailableError",
            "Homebrew could not find the formula class",
        ),
        ("LoadError", "Homebrew could not load a required library"),
        ("SyntaxError", "Ruby reported a syntax error"),
        (
            "Permission denied",
            "Homebrew encountered a permissions error",
        ),
    ];
    let matched: Vec<_> = reasons
        .iter()
        .filter_map(|(needle, reason)| stderr.contains(needle).then_some(*reason))
        .collect();
    format!(
        "Homebrew failed (exit code {:?}); stdout {} bytes, stderr {} bytes; {}",
        output.status.code(),
        output.stdout.len(),
        output.stderr.len(),
        if matched.is_empty() {
            "unclassified failure; inspect the local Homebrew installation".to_owned()
        } else {
            matched.join("; ")
        }
    )
}

#[cfg(unix)]
#[test]
fn brew_failure_summary_classifies_without_echoing_process_output() {
    use std::os::unix::process::ExitStatusExt;
    let output = Output {
        status: std::process::ExitStatus::from_raw(1 << 8),
        stdout: b"private stdout".to_vec(),
        stderr: b"LoadError: sensitive-path secret-value".to_vec(),
    };
    let summary = brew_failure_summary(&output);
    assert!(summary.contains("exit code Some(1)"));
    assert!(summary.contains("could not load a required library"));
    assert!(!summary.contains("sensitive-path"));
    assert!(!summary.contains("secret-value"));
    assert!(!summary.contains("private stdout"));
}

// Explicit lane: cargo test -p vpack --test release --all-features --locked
// brew_native_interoperability -- --ignored --exact --nocapture
#[test]
#[ignore = "requires VPACK_TEST_BREW_BINARY and an already provisioned Homebrew portable Ruby"]
fn brew_native_interoperability() {
    let binary = std::env::var_os("VPACK_TEST_BREW_BINARY")
        .expect("VPACK_TEST_BREW_BINARY must name an installed Homebrew executable");
    let binary = Path::new(&binary);
    assert!(
        binary.is_absolute(),
        "Homebrew executable path must be absolute"
    );
    let canonical = fs::canonicalize(binary).expect("Homebrew executable must exist");
    let repo = canonical
        .parent()
        .and_then(Path::parent)
        .expect("invalid Homebrew layout");
    let vendor = repo.join("Library/Homebrew/vendor");
    let version = fs::read_to_string(vendor.join("portable-ruby-version"))
        .expect("Homebrew portable Ruby version file required");
    let portable = vendor.join("portable-ruby");
    let current = fs::canonicalize(portable.join("current"))
        .expect("preinstalled Homebrew portable Ruby required");
    assert!(
        current
            == fs::canonicalize(portable.join(version.trim()))
                .expect("matching portable Ruby required"),
        "Homebrew portable Ruby must already be current"
    );
    assert!(
        current.join("bin/ruby").is_file() && current.join("bin/bundle").is_file(),
        "Homebrew Ruby and bundler must already be installed"
    );

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), brew_config()).unwrap();
    success(dir.path(), &["package"]);
    let script = dir.path().join("check.rb");
    fs::write(
        &script,
        r#"require "formulary"
formula = Formulary.from_path(ENV.fetch("VPACK_FORMULA"))
abort "wrong formula" unless formula.name == "hello"
abort "wrong version" unless formula.version.to_s == "0.1.0"
abort "wrong description" unless formula.desc == "A tool"
"#,
    )
    .unwrap();
    let cache = dir.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let output = Command::new(binary)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .env("HOMEBREW_CACHE", &cache)
        .env("HOMEBREW_TEMP", dir.path())
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ANALYTICS", "1")
        .env("HOMEBREW_NO_GITHUB_API", "1")
        .env("HOMEBREW_NO_INSTALL_FROM_API", "1")
        .env("VPACK_FORMULA", dir.path().join("dist/hello.rb"))
        .args(["ruby"])
        .arg(script)
        .output()
        .expect("cannot run Homebrew");
    assert!(output.status.success(), "{}", brew_failure_summary(&output));
}

#[test]
fn brew_invalid_plans_fail_before_side_effects() {
    let base = brew_config();
    for bad in [
        base.replace("name = 'hello'", "name = '../bad'"),
        base.replace("bin='hello'", "bin='../evil'"),
        base.replace("arch='arm64'", "arch='unknown'"),
        base.replace("/hello.tar.gz", "/hello.tar.gz?token=secret"),
        base.replace("sha256='", "sha256='bad"),
        format!("{base}\n[[artifact]]\nid='app'\npath='app'\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), bad).unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn brew_rejects_combined_manifest_packages_before_building() {
    let brew = brew_config();
    let brew_package = brew.split_once("[[package]]").unwrap().1;
    let brew_package = brew_package.split_once("[project]").unwrap().0;
    let scoop = scoop_config(
        &format!("https://{}/app.zip", ["example", "org"].join(".")),
        &"a".repeat(64),
        "app.exe",
        "tool",
    );
    for other in [winget_config(), scoop] {
        let package = other.split_once("[[package]]").unwrap().1;
        let package = package.split_once("[project]").unwrap().0;
        for packages in [
            format!("[[package]]{brew_package}\n[[package]]{package}"),
            format!("[[package]]{package}\n[[package]]{brew_package}"),
        ] {
            for artifact in [
                "",
                "\n[[artifact]]\nid='app'\npath='app'\n[artifact.build]\ntool='command'\nargv='touch marker'",
            ] {
                let dir = tempfile::tempdir().unwrap();
                let content = config(&format!("{packages}{artifact}"));
                fs::write(dir.path().join("vpack.toml"), content).unwrap();
                assert!(!run(dir.path(), &["package"]).status.success());
                assert!(!dir.path().join("dist").exists());
                assert!(!dir.path().join("marker").exists());
            }
        }
    }
}

#[test]
fn brew_url_and_text_boundaries_are_enforced() {
    let base = brew_config();
    let host = ["example", "org"].join(".");
    let max_host = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(61)
    );
    let accepted = base.replace(&host, &max_host).replace(".tar.gz", ".ZiP");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), accepted).unwrap();
    success(dir.path(), &["package"]);

    for bad in [
        base.replace(&host, &format!("{}.org", "a".repeat(250))),
        base.replace(&host, &format!("-bad.{host}")),
        base.replace(&host, &format!("bad_.{host}")),
        base.replace("description='A tool'", "description='   '"),
        base.replace("license='MIT'", "license='   '"),
        base.replace(".tar.gz", ".TAR.GZ"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), bad).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn manifest_dns_label_boundaries_are_field_specific_and_preflighted() {
    let host = ["example", "org"].join(".");
    let scoop_url = format!("https://{host}/app.zip");
    let bases = [
        ("brew", brew_config(), "/hello.tar.gz", "homepage"),
        (
            "scoop",
            scoop_config(&scoop_url, &"a".repeat(64), "app.exe", "tool"),
            "/app.zip",
            "homepage",
        ),
    ];
    for (format, base, asset_path, homepage_field) in bases {
        for field in ["url", homepage_field] {
            for length in [63, 64] {
                let label = format!("secret{}", "a".repeat(length - 6));
                let replacement = format!("{label}.org");
                let original = if field == "url" {
                    format!("url='https://{host}{asset_path}'")
                } else if format == "scoop" {
                    format!("homepage='https://{host}/'")
                } else {
                    format!("homepage='https://{host}'")
                };
                let new = original.replace(&host, &replacement);
                let content = base.replace(&original, &new);
                let dir = tempfile::tempdir().unwrap();
                fs::write(dir.path().join("vpack.toml"), content).unwrap();
                let output = run(dir.path(), &["package"]);
                if length == 63 {
                    assert!(output.status.success(), "{format} {field} 63-byte label");
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    assert!(!output.status.success());
                    assert!(stderr.contains(&format!("{format} {field}")), "{stderr}");
                    assert!(!stderr.contains("secret"));
                    assert!(!dir.path().join("dist").exists());
                }
            }
        }
    }
}

#[test]
fn brew_url_errors_identify_field_and_restriction_without_values() {
    let base = brew_config();
    let host = ["example", "org"].join(".");
    for (content, expected) in [
        (
            base.replace("/hello.tar.gz", "/hello.tar.gz?secret=value"),
            "brew url must use HTTPS",
        ),
        (
            base.replace("/hello.tar.gz", "/hello.exe"),
            "brew url must name a .tar.gz or ZIP archive",
        ),
        (
            base.replace(
                &format!("homepage='https://{host}'"),
                &format!("homepage='https://user:secret@{host}'"),
            ),
            "brew homepage must use HTTPS",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        let output = run(dir.path(), &["package"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("secret"));
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn brew_refuses_hardlinked_output() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), brew_config()).unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("original"), "unchanged").unwrap();
    fs::hard_link(
        dir.path().join("original"),
        dir.path().join("dist/hello.rb"),
    )
    .unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join("original")).unwrap(),
        "unchanged"
    );
}

fn winget_config() -> String {
    let host = ["example", "org"].join(".");
    config(&format!(
        "[[package]]\nformat='winget'\nartifacts=[]\n[package.winget]\nidentifier='Publisher.App'\nlocale='en-US'\npublisher='Publisher'\nname='App name'\nlicense='MIT'\ndescription='A tool'\nurl='https://{host}/app.exe'\nsha256='{}'\narchitecture='x64'\ninstaller_type='exe'",
        "a".repeat(64)
    ))
}

#[test]
fn winget_singleton_is_yaml_and_replaced_atomically() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), winget_config()).unwrap();
    for _ in 0..2 {
        success(dir.path(), &["package"]);
        let yaml = fs::read(dir.path().join("dist/Publisher.App.yaml")).unwrap();
        let manifest: serde_yaml::Value = serde_yaml::from_slice(&yaml).unwrap();
        assert_eq!(manifest["ManifestType"].as_str(), Some("singleton"));
        assert_eq!(manifest["ManifestVersion"].as_str(), Some("1.10.0"));
        assert_eq!(
            manifest["PackageIdentifier"].as_str(),
            Some("Publisher.App")
        );
        assert_eq!(manifest["PackageVersion"].as_str(), Some("0.1.0"));
        assert_eq!(manifest["InstallerType"].as_str(), Some("exe"));
        assert_eq!(
            manifest["Installers"][0]["Architecture"].as_str(),
            Some("x64")
        );
        assert_eq!(
            manifest["Installers"][0]["InstallerSha256"].as_str(),
            Some("a".repeat(64).as_str())
        );
    }
}

#[test]
fn winget_invalid_plans_have_no_output_or_build_side_effects() {
    let base = winget_config();
    for bad in [
        base.replace("Publisher.App", "../evil"),
        base.replace("architecture='x64'", "architecture='unknown'"),
        base.replace("installer_type='exe'", "installer_type='zip'"),
        base.replace("sha256='", "sha256='bad"),
        base.replace("/app.exe", "/app.exe?token=secret"),
        base.replace("https://", "https://user:secret@"),
        format!(
            "{base}\n[[artifact]]\nid='app'\npath='app'\n[artifact.build]\ntool='command'\nargv='touch marker'\n"
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), bad).unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
        assert!(!dir.path().join("dist").exists());
        assert!(!dir.path().join("marker").exists());
    }
}

#[test]
fn winget_dns_label_boundary_is_enforced_without_echoing_values() {
    let host = ["example", "org"].join(".");
    for length in [63, 64] {
        let label = format!("secret{}", "a".repeat(length - 6));
        let url = format!("https://{label}.org/app.exe");
        let content = winget_config().replace(&format!("https://{host}/app.exe"), &url);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        let output = run(dir.path(), &["package"]);
        if length == 63 {
            assert!(output.status.success());
            let manifest: serde_yaml::Value = serde_yaml::from_slice(
                &fs::read(dir.path().join("dist/Publisher.App.yaml")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                manifest["Installers"][0]["InstallerUrl"].as_str(),
                Some(url.as_str())
            );
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success());
            assert!(stderr.contains("winget installer URL"));
            assert!(stderr.contains("labels of at most 63 bytes"));
            assert!(!stderr.contains("secret"));
            assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
            assert!(!dir.path().join("dist").exists());
        }
    }
}

#[test]
fn winget_and_scoop_reject_combined_plans_before_building() {
    let winget = winget_config();
    let scoop_config = scoop_config(
        &format!("https://{}/app.zip", ["example", "org"].join(".")),
        &"a".repeat(64),
        "app.exe",
        "tool",
    );
    let scoop = scoop_config
        .split_once("[[package]]")
        .unwrap()
        .1
        .split_once("[project]")
        .unwrap()
        .0;
    let scoop = format!("[[package]]{scoop}");
    let winget_package = winget
        .split_once("[[package]]")
        .unwrap()
        .1
        .split_once("[project]")
        .unwrap()
        .0;
    let winget_package = format!("[[package]]{winget_package}");
    for content in [
        config(&format!("{winget_package}\n{scoop}")),
        config(&format!("{scoop}\n{winget_package}")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let content = format!(
            "{content}\n[[artifact]]\nid='app'\npath='app'\n[artifact.build]\ntool='command'\nargv='touch marker'\n"
        );
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist").exists());
        assert!(!dir.path().join("marker").exists());
    }
}

#[test]
fn winget_reports_invalid_fields_without_echoing_values() {
    let base = winget_config();
    let cases = [
        (base.replace("Publisher.App", "invalid"), "identifier"),
        (
            base.replace("version = '0.1.0'", "version = 'bad/version'"),
            "version",
        ),
        (base.replace("locale='en-US'", "locale='fr-FR'"), "locale"),
        (
            base.replace("publisher='Publisher'", "publisher='x'"),
            "publisher",
        ),
        (base.replace("name='App name'", "name='x'"), "name"),
        (base.replace("license='MIT'", "license='x'"), "license"),
        (
            base.replace("description='A tool'", "description='x'"),
            "description",
        ),
        (base.replace("/app.exe", "/app.exe?secret-value"), "URL"),
        (base.replace("https://", "https://secret-value@"), "URL"),
        (base.replace("sha256='", "sha256='x"), "SHA256"),
        (
            base.replace("architecture='x64'", "architecture='invalid'"),
            "architecture",
        ),
        (
            base.replace("installer_type='exe'", "installer_type='invalid'"),
            "installer_type",
        ),
    ];
    for (content, field) in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        let output = run(dir.path(), &["package"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{field}");
        assert!(stderr.contains(field), "{field}: {stderr}");
        assert!(!stderr.contains("secret-value"));
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn winget_rejects_windows_device_stems_and_accepts_nearby_names() {
    let base = winget_config();
    for identifier in [
        "CON.App",
        "con.App.Extra",
        "PrN.App",
        "AUX.App",
        "nul.App",
        "COM1.App",
        "com9.App",
        "LPT1.App",
        "lpt9.App",
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("vpack.toml"),
            base.replace("Publisher.App", identifier),
        )
        .unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success(), "{identifier}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("identifier"));
        assert!(!dir.path().join("dist").exists());
    }
    for identifier in [
        "CONSOLE.App",
        "COM0.App",
        "COM10.App",
        "LPT0.App",
        "LPT10.App",
        "App.CON",
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("vpack.toml"),
            base.replace("Publisher.App", identifier),
        )
        .unwrap();
        success(dir.path(), &["package"]);
        assert!(
            dir.path()
                .join("dist")
                .join(format!("{identifier}.yaml"))
                .is_file()
        );
    }
}

#[cfg(unix)]
#[test]
fn winget_rejects_hard_linked_output_without_altering_its_alias() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), winget_config()).unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("original"), b"untouched").unwrap();
    fs::hard_link(
        dir.path().join("original"),
        dir.path().join("dist/Publisher.App.yaml"),
    )
    .unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert_eq!(fs::read(dir.path().join("original")).unwrap(), b"untouched");
}

fn scoop_config(url: &str, hash: &str, bin: &str, description: &str) -> String {
    let homepage = format!("https://{}/", ["example", "org"].join("."));
    config(&format!(
        "[[package]]\nformat='scoop'\nartifacts=[]\n[package.scoop]\nurl='{url}'\nsha256='{hash}'\narchitecture='64bit'\nbin='{bin}'\ndescription='{description}'\nhomepage='{homepage}'\nlicense='MIT'"
    ))
}

#[test]
fn scoop_manifest_is_local_architecture_scoped_and_replaceable() {
    let dir = tempfile::tempdir().unwrap();
    let hash = "a".repeat(64);
    let homepage = format!("https://{}/", ["example", "org"].join("."));
    let url = format!("{homepage}app.zip");
    fs::write(
        dir.path().join("vpack.toml"),
        scoop_config(&url, &hash, "app.exe", "A tool"),
    )
    .unwrap();
    for _ in 0..2 {
        success(dir.path(), &["package"]);
        let data: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("dist/hello.json")).unwrap()).unwrap();
        assert_eq!(
            data,
            serde_json::json!({
                "version":"0.1.0", "description":"A tool", "homepage":homepage, "license":"MIT",
                "architecture":{"64bit":{"url":url,"hash":hash,"bin":"app.exe"}}
            })
        );
    }
}

#[test]
fn scoop_rejects_unsafe_metadata_before_build_and_output() {
    let host = ["example", "org"].join(".");
    let url = format!("https://{host}/app.zip");
    for (url, hash, bin, description) in [
        (
            format!("https://user:secret@{host}/app.zip"),
            "a".repeat(64),
            "app.exe",
            "tool",
        ),
        (
            format!("{url}?token=secret"),
            "a".repeat(64),
            "app.exe",
            "tool",
        ),
        (
            format!("http://{host}/app.zip"),
            "a".repeat(64),
            "app.exe",
            "tool",
        ),
        (url.clone(), "oops".into(), "app.exe", "tool"),
        (url.clone(), "a".repeat(64), "../app.exe", "tool"),
        (url.clone(), "a".repeat(64), "app.exe", "bad\nline"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let content = scoop_config(&url, &hash, bin, description);
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn scoop_rejects_devices_and_nonpublic_literals_with_safe_field_errors() {
    let host = ["example", "org"].join(".");
    let good_url = format!("https://{host}/app.zip");
    let base = scoop_config(&good_url, &"a".repeat(64), "app.exe", "tool");
    let mut cases = Vec::new();
    for device in [
        "CON", "nul", "PrN.txt", "aUx", "COM1", "com9.log", "LPT1", "lpt9",
    ] {
        cases.push((
            base.replace("name = 'hello'", &format!("name = '{device}'")),
            "project.name",
        ));
        cases.push((
            base.replace("bin='app.exe'", &format!("bin='{device}.exe'")),
            "bin",
        ));
    }
    for host in [
        "localhost",
        "x.localhost",
        "127.0.0.1",
        "10.0.0.1",
        "192.168.1.1",
        "172.16.0.1",
        "169.254.1.1",
        "[::1]",
        "[fc00::1]",
        "[fe80::1]",
    ] {
        let bad = format!("https://{host}/app.zip");
        cases.push((base.replace(&good_url, &bad), "url"));
        cases.push((
            base.replace(
                &format!("homepage='https://{}/'", ["example", "org"].join(".")),
                &format!("homepage='https://{host}'"),
            ),
            "homepage",
        ));
    }
    for suffix in [
        "local",
        "LOCAL",
        "internal",
        "InTeRnAl",
        "localhost",
        "LoCaLhOsT",
    ] {
        for host in [suffix.to_owned(), ["app", suffix].join(".")] {
            cases.push((
                base.replace(&good_url, &format!("https://{host}/app.zip")),
                "url",
            ));
            cases.push((
                base.replace(
                    &format!("homepage='https://{}/'", ["example", "org"].join(".")),
                    &format!("homepage='https://{host}'"),
                ),
                "homepage",
            ));
        }
    }
    cases.push((base.replace(&"a".repeat(64), "not-a-digest"), "sha256"));
    cases.push((
        base.replace("architecture='64bit'", "architecture='other'"),
        "architecture",
    ));
    cases.push((
        base.replace("description='tool'", "description=''"),
        "description",
    ));
    cases.push((base.replace("license='MIT'", "license=''"), "license"));
    cases.push((
        base.replace("version = '0.1.0'", "version = 'bad version'"),
        "project.version",
    ));
    cases.push((
        base.replace(&good_url, &format!("https://user:private@{host}/app.zip")),
        "url",
    ));
    for (content, field) in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), content).unwrap();
        let output = run(dir.path(), &["package"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(field), "expected {field}: {stderr}");
        assert!(!stderr.contains("private"));
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn scoop_accepts_build_metadata_and_homepage_without_path() {
    let dir = tempfile::tempdir().unwrap();
    let host = ["example", "org"].join(".");
    let content = scoop_config(
        &format!("https://{host}/app.zip"),
        &"a".repeat(64),
        "app.exe",
        "tool",
    )
    .replace("version = '0.1.0'", "version = '1.2.3+build.7'")
    .replace(
        &format!("homepage='https://{host}/'"),
        &format!("homepage='https://{host}'"),
    );
    fs::write(dir.path().join("vpack.toml"), content).unwrap();
    success(dir.path(), &["package"]);
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.path().join("dist/hello.json")).unwrap()).unwrap();
    assert_eq!(data["version"], "1.2.3+build.7");
    assert_eq!(data["homepage"], format!("https://{host}"));
}

#[cfg(unix)]
#[test]
fn scoop_rejects_output_alias_before_unrelated_build() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/hello.json"), b"protected").unwrap();
    let config = format!(
        "{}\n[[artifact]]\nid='build'\npath='dist/hello.json'\n[artifact.build]\ntool='command'\nargv='touch marker'\n",
        scoop_config(
            &format!("https://{}/app.zip", ["example", "org"].join(".")),
            &"a".repeat(64),
            "app.exe",
            "tool"
        )
    );
    fs::write(dir.path().join("vpack.toml"), config).unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert!(!dir.path().join("marker").exists());
    assert_eq!(
        fs::read(dir.path().join("dist/hello.json")).unwrap(),
        b"protected"
    );
}

#[cfg(unix)]
#[test]
fn scoop_and_installer_copy_collision_is_preflighted_in_both_orders() {
    for scoop_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("dist/hello.json"), b"protected").unwrap();
        fs::write(dir.path().join("hello.json"), b"input").unwrap();
        let scoop = scoop_config(
            &format!("https://{}/app.zip", ["example", "org"].join(".")),
            &"a".repeat(64),
            "app.exe",
            "tool",
        );
        let installer = "[[artifact]]\nid='input'\npath='hello.json'\n[[artifact]]\nid='build'\npath='missing'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='install.sh'\nartifacts=['input']\n";
        let body = if scoop_first {
            format!("{scoop}\n{installer}")
        } else {
            format!("{installer}\n{scoop}")
        };
        fs::write(dir.path().join("vpack.toml"), body).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success());
        assert!(!dir.path().join("marker").exists());
        assert_eq!(
            fs::read(dir.path().join("dist/hello.json")).unwrap(),
            b"protected"
        );
        assert_eq!(fs::read(dir.path().join("hello.json")).unwrap(), b"input");
    }
}

#[cfg(unix)]
#[test]
fn scoop_matrix_artifacts_are_rejected_before_build() {
    let dir = tempfile::tempdir().unwrap();
    let scoop = scoop_config(
        &format!("https://{}/app.zip", ["example", "org"].join(".")),
        &"a".repeat(64),
        "app.exe",
        "tool",
    )
    .replace("artifacts=[]", "artifacts=['app']");
    let body = format!(
        "{scoop}\n[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='command'\nargv='touch marker'\n"
    );
    fs::write(dir.path().join("vpack.toml"), body).unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains(
        "matrix packages support only Debian, RPM, pacman, npm, cargo-binstall, installers, zip and tar archives"
    ));
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("dist").exists());
}

#[cfg(unix)]
#[test]
fn npm_rejects_invalid_platform_before_build() {
    for (os, cpu, assertion) in [
        ("win32", "x64", "x64"),
        ("linux", "x64", "arm64"),
        ("linux", "bogus", "bogus"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app'\nnpm_os='{os}'\nnpm_cpu='{assertion}'\n[artifact.build]\ntool='command'\nargv='touch invoked'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='{os}'\ncpu='{cpu}'\nbin='hello'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("invoked").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn npm_rejects_alias_and_matrix_before_effects() {
    use std::os::unix::fs::PermissionsExt;
    for matrix in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        let artifact = if matrix {
            "binary-{os}-{arch}"
        } else {
            "dist/hello-0.1.0.tgz"
        };
        let actual = if matrix {
            "binary-linux-x86_64"
        } else {
            artifact
        };
        fs::write(dir.path().join(actual), b"protected").unwrap();
        fs::set_permissions(dir.path().join(actual), fs::Permissions::from_mode(0o755)).unwrap();
        let extra = format!(
            "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='{artifact}'\nmatrix={matrix}\nnpm_os='linux'\nnpm_cpu='x64'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert_eq!(fs::read(dir.path().join(actual)).unwrap(), b"protected");
    }
}

#[cfg(unix)]
#[test]
fn npm_output_aliases_later_matrix_artifact_before_build() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("app"), b"executable").unwrap();
    fs::set_permissions(dir.path().join("app"), fs::Permissions::from_mode(0o755)).unwrap();
    let output = dir.path().join("dist/hello-0.1.0.tgz");
    fs::write(&output, b"protected").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app'\nnpm_os='linux'\nnpm_cpu='x64'\n[[artifact]]\nid='later'\npath='dist/hello-0.1.0.{os}-{arch}'\nmatrix=true\n[[artifact]]\nid='build'\npath='missing'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'\n[[package]]\nformat='zip'\nartifacts=['later']";
    std::os::unix::fs::symlink(
        "hello-0.1.0.tgz",
        dir.path().join("dist/hello-0.1.0.linux-x86_64"),
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("output destination aliases artifact"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!dir.path().join("marker").exists());
    assert_eq!(fs::read(output).unwrap(), b"protected");
}

#[cfg(unix)]
#[test]
fn npm_matrix_packages_each_asserted_payload() {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    for (arch, bytes) in [
        ("x86_64", b"x64 payload".as_slice()),
        ("aarch64", b"arm payload".as_slice()),
    ] {
        let path = dir.path().join(format!("app-linux-{arch}"));
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let extra = "[[target]]
os='linux'
arch='x86_64'
[[target]]
os='linux'
arch='aarch64'
[[artifact]]
id='app'
path='app-{os}-{arch}'
matrix=true
[artifact.npm_platforms.linux-x86_64]
os='linux'
cpu='x64'
[artifact.npm_platforms.linux-aarch64]
os='linux'
cpu='arm64'
[[package]]
format='npm'
artifacts=['app']
[package.npm]
bin='hello'
[package.npm.platforms.linux-x86_64]
os='linux'
cpu='x64'
[package.npm.platforms.linux-aarch64]
os='linux'
cpu='arm64'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    for (arch, cpu, expected) in [
        ("x86_64", "x64", b"x64 payload".as_slice()),
        ("aarch64", "arm64", b"arm payload".as_slice()),
    ] {
        let file = fs::File::open(
            dir.path()
                .join(format!("dist/hello-0.1.0-linux-{arch}.tgz")),
        )
        .unwrap();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        let mut entries = tar.entries().unwrap();
        let mut json = String::new();
        entries
            .next()
            .unwrap()
            .unwrap()
            .read_to_string(&mut json)
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["name"], "hello");
        assert_eq!(json["version"], "0.1.0");
        assert_eq!(json["os"], serde_json::json!(["linux"]));
        assert_eq!(json["cpu"], serde_json::json!([cpu]));
        let mut payload = Vec::new();
        entries
            .next()
            .unwrap()
            .unwrap()
            .read_to_end(&mut payload)
            .unwrap();
        assert_eq!(payload, expected);
        assert!(entries.next().is_none());
    }
}

#[cfg(unix)]
#[test]
fn npm_matrix_output_alias_fails_before_builder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    let output = dir.path().join("dist/hello-0.1.0-linux-x86_64.tgz");
    fs::write(&output, b"protected").unwrap();
    fs::set_permissions(&output, fs::Permissions::from_mode(0o755)).unwrap();
    let extra = "[[target]]
os='linux'
arch='x86_64'
[[artifact]]
id='app'
path='dist/hello-0.1.0-{os}-{arch}.tgz'
matrix=true
[artifact.npm_platforms.linux-x86_64]
os='linux'
cpu='x64'
[[artifact]]
id='later'
path='missing'
[artifact.build]
tool='command'
argv='touch marker'
[[package]]
format='npm'
artifacts=['app']
[package.npm]
bin='hello'
[package.npm.platforms.linux-x86_64]
os='linux'
cpu='x64'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert!(!dir.path().join("marker").exists());
    assert_eq!(fs::read(output).unwrap(), b"protected");
}

#[cfg(unix)]
#[test]
fn npm_matrix_invalid_assertions_fail_before_builder() {
    let base = "[[target]]
os='linux'
arch='x86_64'
[[artifact]]
id='app'
path='app-{os}-{arch}'
matrix=true
[artifact.build]
tool='command'
argv='touch marker'
[artifact.npm_platforms.linux-x86_64]
os='linux'
cpu='x64'
[[package]]
format='npm'
artifacts=['app']
[package.npm]
bin='hello'
[package.npm.platforms.linux-x86_64]
os='linux'
cpu='x64'";
    for extra in [
        base.replace(
            "[package.npm.platforms.linux-x86_64]",
            "[package.npm.platforms.linux-unknown]",
        ),
        base.replace("cpu='x64'", "cpu='arm64'"),
        base.replace(
            "[artifact.npm_platforms.linux-x86_64]",
            "[artifact.npm_platforms.linux-unknown]",
        ),
        base.replace("arch='x86_64'", "arch='aarch64'"),
        base.replace("os='linux'\narch='x86_64'", "os='windows'\narch='x86_64'"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn npm_archive_is_readable_on_create_and_replace() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("app"), b"executable").unwrap();
    fs::set_permissions(dir.path().join("app"), fs::Permissions::from_mode(0o755)).unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app'\nnpm_os='linux'\nnpm_cpu='x64'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let output = dir.path().join("dist/hello-0.1.0.tgz");
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o7777,
        0o644
    );
    fs::set_permissions(&output, fs::Permissions::from_mode(0o600)).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o7777,
        0o644
    );
    let archive = fs::File::open(output).unwrap();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    assert_eq!(tar.entries().unwrap().count(), 2);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn npm_preflight_accepts_large_sparse_executable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = fs::File::create(dir.path().join("app")).unwrap();
    file.set_len(257 * 1024 * 1024).unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o755))
        .unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app'\nnpm_os='linux'\nnpm_cpu='x64'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["build"]);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires npm; run explicitly offline"]
fn npm_native_interoperability() {
    npm_native_fixture(false);
    npm_native_fixture(true);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn npm_native_fixture(matrix: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (input, extra, output) = if matrix {
        (
            "app-linux-x86_64",
            "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.npm_platforms.linux-x86_64]\nos='linux'\ncpu='x64'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nbin='hello'\n[package.npm.platforms.linux-x86_64]\nos='linux'\ncpu='x64'",
            "dist/hello-0.1.0-linux-x86_64.tgz",
        )
    } else {
        (
            "app",
            "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app'\nnpm_os='linux'\nnpm_cpu='x64'\n[[package]]\nformat='npm'\nartifacts=['app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'",
            "dist/hello-0.1.0.tgz",
        )
    };
    fs::copy(std::env::current_exe().unwrap(), root.join(input)).unwrap();
    fs::set_permissions(root.join(input), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("vpack.toml"), config(extra)).unwrap();
    success(root, &["package"]);
    let archive = root.join(output);
    check_npm_native_archive(&archive);
    fs::create_dir(root.join("home")).unwrap();
    fs::create_dir(root.join("cache")).unwrap();
    fs::create_dir(root.join("consumer")).unwrap();
    fs::create_dir(root.join("repacked")).unwrap();
    fs::write(root.join("userconfig"), "").unwrap();
    fs::write(root.join("globalconfig"), "").unwrap();
    fs::write(
        root.join("consumer/package.json"),
        r#"{"name":"consumer","version":"1.0.0","private":true}"#,
    )
    .unwrap();
    let pack = Command::new("npm")
        .current_dir(root.join("consumer"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("npm_config_cache", root.join("cache"))
        .env("npm_config_userconfig", root.join("userconfig"))
        .env("npm_config_globalconfig", root.join("globalconfig"))
        .env("npm_config_offline", "true")
        .env("npm_config_audit", "false")
        .env("npm_config_fund", "false")
        .args([
            "pack",
            "--offline",
            "--ignore-scripts",
            "--pack-destination",
        ])
        .arg(root.join("repacked"))
        .arg(&archive)
        .output()
        .expect("npm is required");
    assert!(pack.status.success(), "npm local offline pack failed");
    let result = Command::new("npm")
        .current_dir(root.join("consumer"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("npm_config_cache", root.join("cache"))
        .env("npm_config_userconfig", root.join("userconfig"))
        .env("npm_config_globalconfig", root.join("globalconfig"))
        .env("npm_config_offline", "true")
        .env("npm_config_audit", "false")
        .env("npm_config_fund", "false")
        .args([
            "install",
            "--offline",
            "--ignore-scripts",
            "--no-package-lock",
        ])
        .arg(&archive)
        .output()
        .expect("npm is required");
    assert!(
        result.status.success(),
        "npm local offline installation failed"
    );
    let output = Command::new(root.join("consumer/node_modules/.bin/hello"))
        .arg("--list")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("npm_native_interoperability"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn check_npm_native_archive(archive: &std::path::Path) {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(
        fs::File::open(archive).unwrap(),
    ));
    let mut files = std::collections::HashMap::new();
    for item in tar.entries().unwrap() {
        let mut entry = item.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mode = entry.header().mode().unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        files.insert(name, (mode, data));
    }
    assert_eq!(files.len(), 2);
    let json: serde_json::Value = serde_json::from_slice(&files["package/package.json"].1).unwrap();
    assert_eq!(json["bin"]["hello"], "bin/hello");
    assert_eq!(json["os"][0], "linux");
    assert_eq!(json["cpu"][0], "x64");
    assert_ne!(files["package/bin/hello"].0 & 0o111, 0);
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[test]
#[ignore = "requires Linux x86-64 and npm; run explicitly"]
fn npm_native_interoperability() {
    panic!("npm native lane requires Linux x86-64");
}

#[cfg(unix)]
const NUGET_PROJECT: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net11.0</TargetFramework>
    <PackAsTool>true</PackAsTool>
    <ToolCommandName>hello</ToolCommandName>
    <AssemblyName>hello</AssemblyName>
    <PackageId>Npack.Nuget.Test</PackageId>
    <Version>0.1.0</Version>
  </PropertyGroup>
</Project>
"#;

#[cfg(unix)]
fn nuget_script(path: &Path, contents: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn nuget_dotnet(dir: &Path) -> std::path::PathBuf {
    fs::create_dir(dir.join("bin")).unwrap();
    let path = dir.join("bin/dotnet");
    nuget_script(&path, "#!/bin/sh\nexit 1\n");
    path
}

#[cfg(unix)]
fn nuget_project(dir: &Path, contents: &str) {
    fs::create_dir(dir.join("project")).unwrap();
    fs::write(dir.join("project/app.csproj"), contents).unwrap();
}

#[cfg(unix)]
fn nuget_assets(dir: &Path) {
    fs::create_dir_all(dir.join("project/obj")).unwrap();
    fs::write(
        dir.join("project/obj/project.assets.json"),
        b"{\"packageFolders\":{}}",
    )
    .unwrap();
}

#[cfg(unix)]
fn nuget_metadata(executable: &Path) -> String {
    format!(
        "[package.nuget]\nproject = 'project/app.csproj'\nexecutable = '{}'\npackage_id = 'Npack.Nuget.Test'\n",
        executable.display()
    )
}

#[cfg(unix)]
fn nuget_builder() -> &'static str {
    "[[artifact]]\nid = 'app'\npath = 'app'\nrebuild = true\n[artifact.build]\ntool = 'command'\nargv = 'touch builder-ran'\n"
}

#[cfg(unix)]
fn nuget_preflight_fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let executable = nuget_dotnet(dir.path());
    nuget_project(dir.path(), NUGET_PROJECT);
    nuget_assets(dir.path());
    fs::write(dir.path().join("app"), b"existing").unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
    (dir, executable)
}

#[cfg(unix)]
fn nuget_assert_preflight(dir: &Path, expected: &str) {
    let output = run(dir, &["package"]);
    assert!(!output.status.success(), "expected failure: {expected}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(expected),
        "stderr did not contain {expected}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.join("builder-ran").exists());
    assert_eq!(fs::read(dir.join("app")).unwrap(), b"existing");
    assert_eq!(fs::read(dir.join("dist/protected")).unwrap(), b"protected");
    assert_eq!(fs::read_dir(dir.join("dist")).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn nuget_rejects_invalid_metadata_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    let cases = vec![
        (
            config(&format!(
                "{builder}[[package]]\nformat = 'nuget'\nartifacts = []"
            )),
            "nuget requires metadata",
        ),
        (
            config(&format!(
                "{builder}[[package]]\nformat = 'nuget'\nartifacts = ['app']\n{metadata}"
            )),
            "nuget packages require no artifacts",
        ),
        (
            config(&format!(
                "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\ntarget = {{ os = 'linux', arch = 'x86_64' }}\n{metadata}"
            )),
            "nuget packages do not support matrix targets",
        ),
        (
            config(&format!(
                "{builder}[[package]]\nformat = 'zip'\nartifacts = ['app']\n{metadata}"
            )),
            "nuget metadata requires nuget format",
        ),
    ];
    for (text, expected) in cases {
        fs::write(dir.path().join("vpack.toml"), text).unwrap();
        nuget_assert_preflight(dir.path(), expected);
    }
    let text = config(&format!(
        "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n[package.nuget]\nproject = 'project/app.csproj'\nexecutable = '{}'\npackage_id = 'Bad/Id'",
        executable.display()
    ));
    fs::write(dir.path().join("vpack.toml"), text).unwrap();
    nuget_assert_preflight(dir.path(), "invalid nuget package id");
    let text = format!(
        "schema = 1\ndist = 'dist'\n[project]\nname = 'hello'\nversion = '0.1'\n{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
    );
    fs::write(dir.path().join("vpack.toml"), text).unwrap();
    nuget_assert_preflight(
        dir.path(),
        "nuget version must be numeric major.minor.patch",
    );
}

#[cfg(unix)]
fn nuget_required_project_cases() -> Vec<(String, &'static str)> {
    vec![
        (
            NUGET_PROJECT.replace("<PackAsTool>true</PackAsTool>", ""),
            "must declare PackAsTool=true",
        ),
        (
            NUGET_PROJECT.replace(
                "<PackAsTool>true</PackAsTool>",
                "<PackAsTool>false</PackAsTool>",
            ),
            "must declare PackAsTool=true",
        ),
        (
            NUGET_PROJECT.replace("<ToolCommandName>hello</ToolCommandName>", ""),
            "must declare ToolCommandName",
        ),
        (
            NUGET_PROJECT.replace(
                "<ToolCommandName>hello</ToolCommandName>",
                "<ToolCommandName>bad/name</ToolCommandName>",
            ),
            "invalid nuget ToolCommandName",
        ),
        (
            NUGET_PROJECT.replace("<OutputType>Exe</OutputType>", ""),
            "must declare OutputType=Exe",
        ),
        (
            NUGET_PROJECT.replace(
                "<OutputType>Exe</OutputType>",
                "<OutputType>Library</OutputType>",
            ),
            "must declare OutputType=Exe",
        ),
        (
            NUGET_PROJECT.replace("<TargetFramework>net11.0</TargetFramework>", ""),
            "exactly one TargetFramework",
        ),
        (
            NUGET_PROJECT.replace(
                "<TargetFramework>net11.0</TargetFramework>",
                "<TargetFrameworks>net11.0</TargetFrameworks>",
            ),
            "exactly one TargetFramework",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<RuntimeIdentifier>linux-x64</RuntimeIdentifier></PropertyGroup>",
            ),
            "declares unsupported RuntimeIdentifier",
        ),
    ]
}

#[cfg(unix)]
fn nuget_unsupported_property_cases() -> Vec<(String, &'static str)> {
    vec![
        (
            NUGET_PROJECT.replace(
                "</Project>",
                "<PropertyGroup><PACKASTOOL>false</PACKASTOOL></PropertyGroup></Project>",
            ),
            "more than once",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<BaseIntermediateOutputPath>obj2</BaseIntermediateOutputPath></PropertyGroup>",
            ),
            "declares unsupported BaseIntermediateOutputPath",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<RestorePackagesPath>packages</RestorePackagesPath></PropertyGroup>",
            ),
            "declares unsupported RestorePackagesPath",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<RestoreOutputPath>obj2</RestoreOutputPath></PropertyGroup>",
            ),
            "declares unsupported RestoreOutputPath",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<ProjectAssetsFile>elsewhere.json</ProjectAssetsFile></PropertyGroup>",
            ),
            "declares unsupported ProjectAssetsFile",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<PublishDir>publish</PublishDir></PropertyGroup>",
            ),
            "declares unsupported PublishDir",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<GeneratePackageOnBuild>true</GeneratePackageOnBuild></PropertyGroup>",
            ),
            "declares unsupported GeneratePackageOnBuild=true",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "<SelfContained>true</SelfContained></PropertyGroup>",
            ),
            "declares unsupported SelfContained=true",
        ),
    ]
}

#[cfg(unix)]
fn nuget_unsupported_construct_cases() -> Vec<(String, &'static str)> {
    vec![
        (
            NUGET_PROJECT.replace(
                "Sdk=\"Microsoft.NET.Sdk\"",
                "Sdk=\"Microsoft.NET.Sdk.Web\"",
            ),
            "must use Microsoft.NET.Sdk",
        ),
        (
            NUGET_PROJECT.replace(" Sdk=\"Microsoft.NET.Sdk\"", ""),
            "must use Microsoft.NET.Sdk",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "</PropertyGroup><Import Project=\"other.props\" />",
            ),
            "unsupported MSBuild construct",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "</PropertyGroup><Target Name=\"Other\" />",
            ),
            "unsupported MSBuild construct",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "</PropertyGroup><Sdk Name=\"Microsoft.NET.Sdk\" />",
            ),
            "unsupported MSBuild construct",
        ),
        (
            NUGET_PROJECT.replace(
                "</PropertyGroup>",
                "</PropertyGroup><Choose><When Condition=\"true\"><PropertyGroup><PackAsTool>true</PackAsTool></PropertyGroup></When></Choose>",
            ),
            "unsupported MSBuild construct",
        ),
        (
            NUGET_PROJECT.replace(
                "</Project>",
                "<ItemGroup><ProjectReference Include=\"other.csproj\" /></ItemGroup></Project>",
            ),
            "unsupported MSBuild construct",
        ),
        (
            NUGET_PROJECT.replace(
                "</Project>",
                "<ItemGroup><PackageReference Include=\"Fixture.Library\" Version=\"1.0.0\" /></ItemGroup></Project>",
            ),
            "requires packages",
        ),
        (
            NUGET_PROJECT.replace(
                "<AssemblyName>hello</AssemblyName>",
                "<AssemblyName>bad/name</AssemblyName>",
            ),
            "invalid nuget AssemblyName",
        ),
    ]
}

#[cfg(unix)]
fn nuget_unsupported_project_cases() -> Vec<(String, &'static str)> {
    let mut cases = nuget_unsupported_property_cases();
    cases.extend(nuget_unsupported_construct_cases());
    cases
}

#[cfg(unix)]
fn nuget_invalid_tool_projects() -> Vec<(String, &'static str)> {
    let mut cases = nuget_required_project_cases();
    cases.extend(nuget_unsupported_project_cases());
    cases
}

#[cfg(unix)]
fn nuget_invalid_identity_projects() -> Vec<(String, &'static str)> {
    vec![
        (
            NUGET_PROJECT.replace("<PackageId>Npack.Nuget.Test</PackageId>", ""),
            "must declare PackageId",
        ),
        (
            NUGET_PROJECT.replace(
                "<PackageId>Npack.Nuget.Test</PackageId>",
                "<PackageId>Other.Id</PackageId>",
            ),
            "PackageId does not match",
        ),
        (
            NUGET_PROJECT.replace("<Version>0.1.0</Version>", ""),
            "must declare Version",
        ),
        (
            NUGET_PROJECT.replace("<Version>0.1.0</Version>", "<Version>0.2.0</Version>"),
            "Version does not match",
        ),
        (
            NUGET_PROJECT.replace(
                "<Version>0.1.0</Version>",
                "<Version>0.1.0</Version><PackageVersion>0.2.0</PackageVersion>",
            ),
            "PackageVersion does not match",
        ),
        (
            NUGET_PROJECT.replace(
                "<Version>0.1.0</Version>",
                "<Version>0.1.0</Version><IsPackable>false</IsPackable>",
            ),
            "must be packable",
        ),
        (
            NUGET_PROJECT.replace(
                "<PackAsTool>true</PackAsTool>",
                "<PackAsTool Condition=\"'$(Configuration)' == 'Release'\">true</PackAsTool>",
            ),
            "must not be conditional",
        ),
        (
            NUGET_PROJECT.replace(
                "<PackAsTool>true</PackAsTool>",
                "<PackAsTool condition=\"true\">true</PackAsTool>",
            ),
            "must not be conditional",
        ),
        (
            format!("{NUGET_PROJECT}<Project Sdk=\"Microsoft.NET.Sdk\" />"),
            "multiple roots",
        ),
        (
            NUGET_PROJECT.replace(
                "<PropertyGroup>",
                "<PropertyGroup Condition=\"'$(Configuration)' == 'Release'\">",
            ),
            "must not be conditional",
        ),
        (
            format!("<!DOCTYPE Project>\n{NUGET_PROJECT}"),
            "must not contain a doctype",
        ),
        (
            NUGET_PROJECT.replace("</Project>", ""),
            "invalid nuget project",
        ),
    ]
}

#[cfg(unix)]
fn nuget_invalid_projects() -> Vec<(String, &'static str)> {
    let mut cases = nuget_invalid_tool_projects();
    cases.extend(nuget_invalid_identity_projects());
    cases
}

#[cfg(unix)]
#[test]
fn nuget_rejects_invalid_project_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    for (project, expected) in nuget_invalid_projects() {
        fs::write(dir.path().join("project/app.csproj"), project).unwrap();
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!(
                "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
            )),
        )
        .unwrap();
        nuget_assert_preflight(dir.path(), expected);
    }
}

#[cfg(unix)]
#[test]
fn nuget_rejects_implicit_project_imports_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    for name in [
        "Directory.Build.props",
        "Directory.Build.targets",
        "Directory.Packages.props",
        "global.json",
    ] {
        let path = dir.path().join("project").join(name);
        fs::write(&path, b"{}").unwrap();
        nuget_assert_preflight(dir.path(), "unsupported");
        fs::remove_file(path).unwrap();
    }
}

#[cfg(unix)]
fn nuget_metadata_with_packages(executable: &Path, packages: &Path) -> String {
    format!(
        "[package.nuget]\nproject = 'project/app.csproj'\nexecutable = '{}'\npackage_id = 'Npack.Nuget.Test'\npackages = '{}'\n",
        executable.display(),
        packages.display()
    )
}

#[cfg(unix)]
#[test]
fn nuget_requires_matching_restore_cache() {
    let (dir, executable) = nuget_preflight_fixture();
    let project = dir.path().join("project");
    fs::write(
        project.join("app.csproj"),
        NUGET_PROJECT.replace(
            "</Project>",
            "<ItemGroup><PackageReference Include=\"Fixture.Library\" Version=\"1.0.0\" /></ItemGroup></Project>",
        ),
    )
    .unwrap();
    let cache = dir.path().join("cache");
    fs::create_dir(&cache).unwrap();
    let write = |metadata: &str| {
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!(
                "[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
            )),
        )
        .unwrap();
    };
    let metadata = nuget_metadata_with_packages(&executable, &cache);
    fs::remove_file(project.join("obj/project.assets.json")).unwrap();
    write(&metadata);
    nuget_assert_preflight(dir.path(), "must be restored");
    fs::write(
        project.join("obj/project.assets.json"),
        b"{\"packageFolders\":{}}",
    )
    .unwrap();
    nuget_assert_preflight(dir.path(), "do not match the project restore assets");
    fs::write(
        project.join("obj/project.assets.json"),
        format!("{{\"packageFolders\":{{\"{}\":{{}}}}}}", cache.display()),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dotnet pack failed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let relative = nuget_metadata_with_packages(&executable, Path::new("cache"));
    write(&relative);
    nuget_assert_preflight(dir.path(), "must be an absolute path");
    let missing = nuget_metadata_with_packages(&executable, &dir.path().join("missing"));
    write(&missing);
    nuget_assert_preflight(dir.path(), "cannot inspect nuget packages");
    let inside = nuget_metadata_with_packages(&executable, &project.join("cache"));
    fs::create_dir(project.join("cache")).unwrap();
    write(&inside);
    nuget_assert_preflight(dir.path(), "outside the project directory");
}

#[cfg(unix)]
#[test]
fn nuget_rejects_planned_writes_under_project_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    let write = |extra: &str, dist: &str| {
        fs::write(
            dir.path().join("vpack.toml"),
            format!(
                "schema = 1\ndist = '{dist}'\n[project]\nname = 'hello'\nversion = '0.1.0'\n{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}{extra}"
            ),
        )
        .unwrap();
    };
    write("", "project/dist");
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("planned output is inside a NuGet project root"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    let artifact = "[[artifact]]\nid = 'inside'\npath = 'project/build/app'\nrebuild = true\n[artifact.build]\ntool = 'command'\nargv = 'touch builder-ran'\n";
    write(artifact, "dist");
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("planned output is inside a NuGet project root"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert!(!dir.path().join("project/build").exists());
    write("", "dist");
    fs::create_dir(project_tmp(dir.path())).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("TMPDIR", project_tmp(dir.path()))
        .arg("package")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("temporary directory is inside a project root"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
}

#[cfg(unix)]
fn project_tmp(dir: &Path) -> std::path::PathBuf {
    dir.join("project/tmp")
}

#[cfg(unix)]
#[test]
fn nuget_refuses_to_replace_existing_output_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    let destination = dir.path().join("dist/Npack.Nuget.Test.0.1.0.nupkg");
    fs::write(&destination, b"existing").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("already exists"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&destination).unwrap(), b"existing");
    assert!(!dir.path().join("builder-ran").exists());
}

#[cfg(unix)]
#[test]
fn nuget_rejects_hardlinked_artifact_destinations_before_build() {
    use std::os::unix::fs::MetadataExt;
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    fs::write(
        dir.path().join("project/Program.cs"),
        b"class Program { static void Main() {} }",
    )
    .unwrap();
    fs::remove_file(dir.path().join("app")).unwrap();
    for source in ["project/Program.cs", "project/obj/project.assets.json"] {
        let source = dir.path().join(source);
        let before = fs::read(&source).unwrap();
        fs::hard_link(&source, dir.path().join("app")).unwrap();
        assert_eq!(fs::metadata(&source).unwrap().nlink(), 2);
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("aliases a file in a NuGet project root"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!dir.path().join("builder-ran").exists());
        assert_eq!(fs::read(&source).unwrap(), before);
        fs::remove_file(dir.path().join("app")).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn nuget_rejects_symlinked_project_input_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::remove_file(dir.path().join("app")).unwrap();
    fs::write(dir.path().join("app"), b"external-output").unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("app"),
        dir.path().join("project/Program.cs"),
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("symlink or reparse point"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert_eq!(
        fs::read(dir.path().join("app")).unwrap(),
        b"external-output"
    );
    assert_eq!(
        fs::read_link(dir.path().join("project/Program.cs")).unwrap(),
        dir.path().join("app")
    );
}

#[cfg(unix)]
#[test]
fn nuget_rejects_dangling_project_symlink_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::remove_file(dir.path().join("app")).unwrap();
    let future = dir.path().join("future-output");
    std::os::unix::fs::symlink(&future, dir.path().join("project/Program.cs")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("symlink or reparse point"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert!(!future.exists());
    assert_eq!(
        fs::read_link(dir.path().join("project/Program.cs")).unwrap(),
        future
    );
}

#[cfg(unix)]
#[test]
fn nuget_rejects_project_root_symlink_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::rename(dir.path().join("project"), dir.path().join("real-project")).unwrap();
    std::os::unix::fs::symlink("real-project", dir.path().join("project")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("symlink or reparse point"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert_eq!(
        fs::read(dir.path().join("real-project/app.csproj")).unwrap(),
        NUGET_PROJECT.as_bytes()
    );
}

#[cfg(unix)]
#[test]
fn nuget_rejects_ancestor_symlink_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata =
        nuget_metadata(&executable).replace("project/app.csproj", "ancestor/project/app.csproj");
    let builder = nuget_builder();
    std::os::unix::fs::symlink(dir.path(), dir.path().join("ancestor")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("symlink or reparse point"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
}

#[cfg(unix)]
#[test]
fn nuget_rejects_project_traversal_depth_without_existing_output() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::remove_file(dir.path().join("app")).unwrap();
    let mut deep = dir.path().join("project");
    for index in 0..34 {
        deep.push(format!("d{index}"));
        fs::create_dir(&deep).unwrap();
    }
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("depth bound"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert!(!dir.path().join("app").exists());
}

#[cfg(unix)]
#[test]
fn nuget_accepts_safe_project_directory() {
    let (dir, executable) = nuget_preflight_fixture();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[package]]\nformat = 'nuget'\nartifacts = []\n{}",
            nuget_metadata(&executable)
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dotnet pack failed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("symlink"));
}

#[cfg(unix)]
#[test]
fn nuget_rejects_hidden_vcs_hardlink_before_build() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    let builder = nuget_builder();
    fs::remove_file(dir.path().join("app")).unwrap();
    fs::create_dir_all(dir.path().join("project/.git/objects")).unwrap();
    let hidden = dir.path().join("project/.git/objects/input");
    fs::write(&hidden, b"hidden-input").unwrap();
    fs::hard_link(&hidden, dir.path().join("app")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("aliases a file in a NuGet project root"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("builder-ran").exists());
    assert_eq!(fs::read(&hidden).unwrap(), b"hidden-input");
}

#[cfg(unix)]
#[test]
fn nuget_allows_normal_existing_artifact_output() {
    let (dir, executable) = nuget_preflight_fixture();
    let metadata = nuget_metadata(&executable);
    fs::remove_file(dir.path().join("app")).unwrap();
    fs::write(dir.path().join("seed"), b"seed").unwrap();
    fs::write(dir.path().join("app"), b"old").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[artifact]]\nid = 'app'\npath = 'app'\nrebuild = true\n[artifact.build]\ntool = 'command'\nargv = 'cp seed {{out}}'\n[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
        )),
    )
    .unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dotnet pack failed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.path().join("app")).unwrap(), b"seed");
}

#[cfg(unix)]
#[test]
fn nuget_build_skips_package_only_project_validation() {
    let dir = tempfile::tempdir().unwrap();
    let executable = nuget_dotnet(dir.path());
    fs::write(dir.path().join("seed"), b"seed").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[artifact]]\nid = 'app'\npath = 'app'\nrebuild = true\n[artifact.build]\ntool = 'command'\nargv = 'cp seed {{out}}'\n[[package]]\nformat = 'nuget'\nartifacts = []\n[package.nuget]\nproject = 'missing.csproj'\nexecutable = '{}'\npackage_id = 'Npack.Nuget.Test'\n",
            executable.display()
        )),
    )
    .unwrap();
    success(dir.path(), &["build"]);
    assert_eq!(fs::read(dir.path().join("app")).unwrap(), b"seed");
    fs::remove_file(dir.path().join("app")).unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot inspect nuget project"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.path().join("app").exists());
}

#[cfg(unix)]
fn nuget_bad_packages() -> Vec<(FakeNupkg<'static>, &'static str)> {
    let valid = nuget_valid_fake();
    let mut cases = nuget_bad_identity_cases(valid);
    cases.extend(nuget_bad_runtime_cases(valid));
    cases
}

#[cfg(unix)]
fn nuget_bad_identity_cases(valid: FakeNupkg<'static>) -> Vec<(FakeNupkg<'static>, &'static str)> {
    vec![
        (
            FakeNupkg {
                id: "Other.Id",
                ..valid
            },
            "metadata does not match package_id",
        ),
        (
            FakeNupkg {
                version: "0.2.0",
                ..valid
            },
            "identity",
        ),
        (
            FakeNupkg {
                tool: false,
                ..valid
            },
            "not a .NET tool",
        ),
        (
            FakeNupkg {
                tfm: "net10.0",
                ..valid
            },
            "tool layout",
        ),
        (
            FakeNupkg {
                rid: Some("linux-x64"),
                ..valid
            },
            "tool layout",
        ),
        (
            FakeNupkg {
                commands: &[("other", "hello.dll")],
                ..valid
            },
            "command does not match",
        ),
        (
            FakeNupkg {
                commands: &[("hello", "hello.dll"), ("other", "hello.dll")],
                ..valid
            },
            "multiple tool commands",
        ),
        (
            FakeNupkg {
                commands: &[("hello", "other.dll")],
                entry: "other.dll",
                ..valid
            },
            "entry point does not match",
        ),
        (
            FakeNupkg {
                write_entry: false,
                ..valid
            },
            "entry point is missing",
        ),
        (
            FakeNupkg {
                write_runtime: false,
                ..valid
            },
            "runtime configuration is missing",
        ),
    ]
}

#[cfg(unix)]
fn nuget_runtime_case(valid: FakeNupkg<'static>, runtime: &'static str) -> FakeNupkg<'static> {
    FakeNupkg {
        runtime: Some(runtime),
        ..valid
    }
}

#[cfg(unix)]
fn nuget_bad_runtime_cases(valid: FakeNupkg<'static>) -> Vec<(FakeNupkg<'static>, &'static str)> {
    vec![
        (
            nuget_runtime_case(valid, "{}"),
            "invalid nuget package runtime configuration",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0"}}}"#,
            ),
            "invalid nuget package runtime configuration",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.AspNetCore.App","version":"11.0.0"}}}"#,
            ),
            "unsupported framework",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}"#,
            ),
            "framework version is incompatible",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0"}}}"#,
            ),
            "framework version",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0-"}}}"#,
            ),
            "framework version",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0+garbage"}}}"#,
            ),
            "framework version",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0-preview.1"}}}"#,
            ),
            "framework version",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0.0"}}}"#,
            ),
            "framework version",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net10.0","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}"#,
            ),
            "target framework does not match",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","includedFrameworks":[{"name":"Microsoft.NETCore.App","version":"11.0.0"}]}}"#,
            ),
            "not framework-dependent",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0"},"runtimeIdentifier":"linux-x64"}}"#,
            ),
            "runtime identifier",
        ),
        (
            nuget_runtime_case(
                valid,
                r#"{"runtimeOptions":{"tfm":"net11.0","framework":{"name":"Microsoft.NETCore.App","version":"11.0.0"},"frameworks":[{"name":"Microsoft.NETCore.App","version":"11.0.0"}]}}"#,
            ),
            "multiple frameworks",
        ),
    ]
}

#[cfg(unix)]
#[test]
fn nuget_rejects_generated_metadata_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let executable = nuget_dotnet(dir.path());
    nuget_project(dir.path(), NUGET_PROJECT);
    nuget_assets(dir.path());
    nuget_script(
        &executable,
        r#"#!/bin/sh
set -eu
out=
prev=
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then out=$arg; fi
  prev=$arg
done
mkdir -p "$out"
cp fake.nupkg "$out/Npack.Nuget.Test.0.1.0.nupkg"
"#,
    );
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[package]]\nformat = 'nuget'\nartifacts = []\n{}",
            nuget_metadata(&executable)
        )),
    )
    .unwrap();
    let cases = nuget_bad_packages();
    for (fake, expected) in cases {
        nuget_fake_package(&dir.path().join("project/fake.nupkg"), &fake);
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "stderr did not contain {expected}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !dir.path()
                .join("dist/Npack.Nuget.Test.0.1.0.nupkg")
                .exists()
        );
    }
}

#[cfg(unix)]
fn nuget_eocd(entries: u16, central_size: u32, central_offset: u32, comment: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&entries.to_le_bytes());
    bytes.extend_from_slice(&entries.to_le_bytes());
    bytes.extend_from_slice(&central_size.to_le_bytes());
    bytes.extend_from_slice(&central_offset.to_le_bytes());
    bytes.extend_from_slice(&comment.to_le_bytes());
    bytes
}

#[cfg(unix)]
fn nuget_crafted_archive(entries: u16, central_size: u32, central_offset: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    bytes.resize(64, 0);
    bytes.extend_from_slice(&nuget_eocd(entries, central_size, central_offset, 0));
    bytes
}

#[cfg(unix)]
fn nuget_ambiguous_archive() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    bytes.extend_from_slice(&nuget_eocd(0, 0, 0, 22));
    bytes.extend_from_slice(&nuget_eocd(0, 0, 0, 0));
    bytes
}

#[cfg(unix)]
fn nuget_crafted_central_overflow() -> Vec<u8> {
    let central_offset = 64usize;
    let mut bytes = vec![0u8; central_offset];
    bytes[..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
    let mut header = [0u8; 46];
    header[..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
    header[28..30].copy_from_slice(&4096u16.to_le_bytes());
    header[30..32].copy_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&nuget_eocd(
        1,
        46,
        u32::try_from(central_offset).unwrap(),
        0,
    ));
    bytes
}

#[cfg(unix)]
fn nuget_earlier_eocd_invalid_final() -> Vec<u8> {
    let central_offset = 129_000usize;
    let eocd_offset = central_offset + 46;
    let mut bytes = vec![0u8; eocd_offset + 22];
    bytes[..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
    bytes[10_000..10_022].copy_from_slice(&nuget_eocd(u16::MAX, u32::MAX, 0, 0));
    bytes[eocd_offset..eocd_offset + 22].copy_from_slice(&nuget_eocd(
        1,
        46,
        u32::try_from(central_offset).unwrap(),
        0,
    ));
    bytes
}

#[cfg(unix)]
#[test]
fn nuget_rejects_unsafe_archive_layout_before_zip_reader() {
    let dir = tempfile::tempdir().unwrap();
    let executable = nuget_dotnet(dir.path());
    nuget_project(dir.path(), NUGET_PROJECT);
    nuget_assets(dir.path());
    nuget_script(
        &executable,
        r#"#!/bin/sh
set -eu
out=
prev=
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then out=$arg; fi
  prev=$arg
done
mkdir -p "$out"
cp fake.nupkg "$out/Npack.Nuget.Test.0.1.0.nupkg"
"#,
    );
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[package]]\nformat = 'nuget'\nartifacts = []\n{}",
            nuget_metadata(&executable)
        )),
    )
    .unwrap();
    for (bytes, expected) in [
        (
            nuget_crafted_archive(1, 32 * 1024 * 1024 + 1, 0),
            "central directory is too large",
        ),
        (nuget_crafted_archive(4097, 46, 18), "has too many entries"),
        (nuget_crafted_archive(u16::MAX, 0, 0), "ZIP64"),
        (
            nuget_crafted_archive(1, 46, 0),
            "not adjacent to the end record",
        ),
        (nuget_ambiguous_archive(), "has no entries"),
        (nuget_crafted_central_overflow(), "exceed the declared size"),
        (
            nuget_earlier_eocd_invalid_final(),
            "central directory header is invalid",
        ),
    ] {
        fs::write(dir.path().join("project/fake.nupkg"), bytes).unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "stderr did not contain {expected}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !dir.path()
                .join("dist/Npack.Nuget.Test.0.1.0.nupkg")
                .exists()
        );
    }
}

#[cfg(unix)]
#[test]
fn nuget_rejects_unsafe_paths_before_build() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, executable) = nuget_preflight_fixture();
    let builder = nuget_builder();
    let write = |metadata: &str, dist: &str| {
        fs::write(
            dir.path().join("vpack.toml"),
            format!(
                "schema = 1\ndist = '{dist}'\n[project]\nname = 'hello'\nversion = '0.1.0'\n{builder}[[package]]\nformat = 'nuget'\nartifacts = []\n{metadata}"
            ),
        )
        .unwrap();
    };
    let metadata = nuget_metadata(&executable);
    fs::remove_file(dir.path().join("project/app.csproj")).unwrap();
    write(&metadata, "dist");
    nuget_assert_preflight(dir.path(), "cannot inspect nuget project");
    fs::write(dir.path().join("project/real.csproj"), NUGET_PROJECT).unwrap();
    std::os::unix::fs::symlink("real.csproj", dir.path().join("project/app.csproj")).unwrap();
    write(&metadata, "dist");
    nuget_assert_preflight(dir.path(), "symlink or reparse point");
    fs::remove_file(dir.path().join("project/app.csproj")).unwrap();
    fs::rename(
        dir.path().join("project/real.csproj"),
        dir.path().join("project/app.csproj"),
    )
    .unwrap();
    let relative = metadata.replace(
        &format!("executable = '{}'", executable.display()),
        "executable = 'bin/dotnet'",
    );
    write(&relative, "dist");
    nuget_assert_preflight(dir.path(), "must be an absolute path");
    let missing = metadata.replace(
        &format!("executable = '{}'", executable.display()),
        "executable = '/nonexistent/dotnet'",
    );
    write(&missing, "dist");
    nuget_assert_preflight(dir.path(), "cannot inspect dotnet host");
    let not_dotnet = dir.path().join("bin/not-dotnet");
    nuget_script(&not_dotnet, "#!/bin/sh\nexit 1\n");
    let wrong_name = metadata.replace(
        &format!("executable = '{}'", executable.display()),
        &format!("executable = '{}'", not_dotnet.display()),
    );
    write(&wrong_name, "dist");
    nuget_assert_preflight(dir.path(), "must be named dotnet");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();
    write(&metadata, "dist");
    nuget_assert_preflight(dir.path(), "must be executable");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let destination = dir.path().join("dist/Npack.Nuget.Test.0.1.0.nupkg");
    fs::hard_link(dir.path().join("project/app.csproj"), &destination).unwrap();
    write(&metadata, "dist");
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("aliases the project file"));
    assert!(!dir.path().join("builder-ran").exists());
    fs::remove_file(&destination).unwrap();
    std::os::unix::fs::symlink(dir.path().join("dist/protected"), &destination).unwrap();
    let output = run(dir.path(), &["package"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("symlink"));
    assert!(!dir.path().join("builder-ran").exists());
    assert_eq!(
        fs::read(dir.path().join("dist/protected")).unwrap(),
        b"protected"
    );
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct FakeNupkg<'a> {
    id: &'a str,
    version: &'a str,
    tool: bool,
    tfm: &'a str,
    rid: Option<&'a str>,
    commands: &'a [(&'a str, &'a str)],
    entry: &'a str,
    write_entry: bool,
    write_runtime: bool,
    runtime: Option<&'a str>,
}

#[cfg(unix)]
fn nuget_valid_runtime(tfm: &str) -> String {
    let version = tfm.strip_prefix("net").unwrap_or(tfm);
    let major = version.split('.').next().unwrap_or("0");
    format!(
        "{{\"runtimeOptions\":{{\"tfm\":\"{tfm}\",\"framework\":{{\"name\":\"Microsoft.NETCore.App\",\"version\":\"{major}.0.0\"}}}}}}"
    )
}

#[cfg(unix)]
fn nuget_fake_package(path: &Path, fake: &FakeNupkg<'_>) {
    use std::io::Write as _;
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file(format!("{}.nuspec", fake.id), options)
        .unwrap();
    let types = if fake.tool {
        "<packageTypes><packageType name=\"DotnetTool\" /></packageTypes>"
    } else {
        ""
    };
    write!(
        zip,
        "<?xml version=\"1.0\"?><package><metadata><id>{}</id><version>{}</version>{types}</metadata></package>",
        fake.id, fake.version
    )
    .unwrap();
    let base = fake.rid.map_or_else(
        || format!("tools/{}/any", fake.tfm),
        |rid| format!("tools/{}/{}", fake.tfm, rid),
    );
    zip.start_file(format!("{base}/DotnetToolSettings.xml"), options)
        .unwrap();
    let mut commands = String::new();
    for (name, entry) in fake.commands {
        use std::fmt::Write as _;
        write!(
            commands,
            "<Command Name=\"{name}\" EntryPoint=\"{entry}\" Runner=\"dotnet\" />"
        )
        .unwrap();
    }
    write!(
        zip,
        "<?xml version=\"1.0\"?><DotNetCliTool Version=\"1\"><Commands>{commands}</Commands></DotNetCliTool>"
    )
    .unwrap();
    if fake.write_entry {
        zip.start_file(format!("{base}/{}", fake.entry), options)
            .unwrap();
        zip.write_all(b"dll").unwrap();
    }
    if fake.write_runtime {
        let stem = fake.entry.strip_suffix(".dll").unwrap_or(fake.entry);
        zip.start_file(format!("{base}/{stem}.runtimeconfig.json"), options)
            .unwrap();
        let runtime = fake
            .runtime
            .map_or_else(|| nuget_valid_runtime(fake.tfm), str::to_owned);
        zip.write_all(runtime.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(unix)]
fn nuget_valid_fake() -> FakeNupkg<'static> {
    FakeNupkg {
        id: "Npack.Nuget.Test",
        version: "0.1.0",
        tool: true,
        tfm: "net11.0",
        rid: None,
        commands: &[("hello", "hello.dll")],
        entry: "hello.dll",
        write_entry: true,
        write_runtime: true,
        runtime: None,
    }
}

#[cfg(unix)]
#[test]
fn nuget_pack_uses_private_scratch_and_preserves_existing_output() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let executable = nuget_dotnet(dir.path());
    nuget_project(dir.path(), NUGET_PROJECT);
    nuget_assets(dir.path());
    nuget_fake_package(&dir.path().join("project/fake.nupkg"), &nuget_valid_fake());
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/keep.nupkg"), b"keep").unwrap();
    nuget_script(
        &executable,
        r#"#!/bin/sh
set -eu
out=
prev=
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then out=$arg; fi
  prev=$arg
done
printf '%s\n' "$@" > invoked
printf '%s\n' "$HOME" "$DOTNET_CLI_HOME" "$NUGET_PACKAGES" "$TMPDIR" > env
mkdir -p "$out"
cp fake.nupkg "$out/Npack.Nuget.Test.0.1.0.nupkg"
"#,
    );
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[package]]\nformat = 'nuget'\nartifacts = []\n{}",
            nuget_metadata(&executable)
        )),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    let output = dir.path().join("dist/Npack.Nuget.Test.0.1.0.nupkg");
    let expected_bytes = fs::read(dir.path().join("project/fake.nupkg")).unwrap();
    assert_eq!(fs::read(&output).unwrap(), expected_bytes);
    assert_eq!(
        fs::read(dir.path().join("dist/keep.nupkg")).unwrap(),
        b"keep"
    );
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o777,
        0o644
    );
    let invoked = fs::read_to_string(dir.path().join("project/invoked")).unwrap();
    for expected in [
        "pack",
        "--no-restore",
        "--disable-build-servers",
        "--configfile",
        "-p:OutputPath=",
        "-p:IntermediateOutputPath=",
        "-p:NuspecOutputPath=",
    ] {
        assert!(invoked.contains(expected), "missing {expected}: {invoked}");
    }
    let environment = fs::read_to_string(dir.path().join("project/env")).unwrap();
    let lines: Vec<_> = environment.lines().collect();
    assert_eq!(lines.len(), 4);
    for value in &lines {
        assert!(value.contains("vpack-nuget-"), "not private: {value}");
    }
    let host_home = std::env::var("HOME").unwrap_or_default();
    assert_ne!(lines[0], host_home);
    let invoked_before = fs::read(dir.path().join("project/invoked")).unwrap();
    let second = run(dir.path(), &["package"]);
    assert!(!second.status.success());
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("already exists"),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(fs::read(&output).unwrap(), expected_bytes);
    assert_eq!(
        fs::read(dir.path().join("project/invoked")).unwrap(),
        invoked_before
    );
}

#[cfg(unix)]
#[test]
fn nuget_rejects_unexpected_pack_results() {
    let cases = [
        (
            "#!/bin/sh\nset -eu\nout=\nprev=\nfor arg in \"$@\"; do if [ \"$prev\" = \"-o\" ]; then out=$arg; fi; prev=$arg; done\nmkdir -p \"$out\"\n",
            "dotnet pack produced no package",
        ),
        (
            "#!/bin/sh\nset -eu\nout=\nprev=\nfor arg in \"$@\"; do if [ \"$prev\" = \"-o\" ]; then out=$arg; fi; prev=$arg; done\nmkdir -p \"$out\"\nprintf first > \"$out/Npack.Nuget.Test.0.1.0.nupkg\"\nprintf second > \"$out/Extra.0.1.0.nupkg\"\n",
            "dotnet pack produced multiple packages",
        ),
        (
            "#!/bin/sh\nset -eu\nout=\nprev=\nfor arg in \"$@\"; do if [ \"$prev\" = \"-o\" ]; then out=$arg; fi; prev=$arg; done\nmkdir -p \"$out\"\nprintf wrong > \"$out/Other.0.1.0.nupkg\"\n",
            "dotnet pack produced an unexpected package",
        ),
        ("#!/bin/sh\nexit 7\n", "dotnet pack failed"),
    ];
    for (script, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let executable = nuget_dotnet(dir.path());
        nuget_project(dir.path(), NUGET_PROJECT);
        nuget_assets(dir.path());
        nuget_script(&executable, script);
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("dist/keep.nupkg"), b"keep").unwrap();
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!(
                "[[package]]\nformat = 'nuget'\nartifacts = []\n{}",
                nuget_metadata(&executable)
            )),
        )
        .unwrap();
        let output = run(dir.path(), &["package"]);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "stderr did not contain {expected}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(dir.path().join("dist/keep.nupkg")).unwrap(),
            b"keep"
        );
        assert!(
            !dir.path()
                .join("dist/Npack.Nuget.Test.0.1.0.nupkg")
                .exists()
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_path(dotnet: &Path) -> std::ffi::OsString {
    std::env::join_paths([
        dotnet.parent().unwrap().to_owned(),
        std::path::PathBuf::from("/usr/bin"),
        std::path::PathBuf::from("/bin"),
    ])
    .unwrap()
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_dotnet() -> (std::path::PathBuf, String) {
    let dotnet = std::env::var_os("VPACK_TEST_DOTNET_BINARY")
        .map(std::path::PathBuf::from)
        .expect("VPACK_TEST_DOTNET_BINARY must name the absolute .NET SDK host");
    assert!(
        dotnet.is_absolute(),
        "VPACK_TEST_DOTNET_BINARY must be absolute"
    );
    assert!(dotnet.is_file(), "VPACK_TEST_DOTNET_BINARY must be a file");
    let version = Command::new(&dotnet)
        .arg("--version")
        .env_clear()
        .env("PATH", nuget_native_path(&dotnet))
        .output()
        .expect(".NET SDK host must execute");
    assert!(version.status.success(), ".NET SDK host must run");
    let version = String::from_utf8_lossy(&version.stdout);
    let major = version
        .trim()
        .split('.')
        .next()
        .expect("SDK version must contain a major component");
    (dotnet, format!("net{major}.0"))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_command(dotnet: &Path, home: &Path, tmp: &Path, packages: &Path) -> Command {
    let mut command = Command::new(dotnet);
    command
        .env_clear()
        .env("PATH", nuget_native_path(dotnet))
        .env("HOME", home)
        .env("DOTNET_CLI_HOME", home)
        .env("NUGET_PACKAGES", packages)
        .env("TMPDIR", tmp)
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE", "1")
        .env("DOTNET_SDK_VULNERABILITY_CHECK_DISABLE", "1")
        .env("DOTNET_HOST_PATH", dotnet)
        .env("MSBUILDDISABLENODEREUSE", "1");
    command
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_success(mut command: Command, context: &str) -> std::process::Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{context}: {error}"));
    assert!(
        output.status.success(),
        "{context}: {} stdout: {} stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_library(
    dotnet: &Path,
    home: &Path,
    tmp: &Path,
    cache: &Path,
    feed: &Path,
    library: &Path,
    framework: &str,
) {
    fs::write(
        library.join("Library.csproj"),
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>{framework}</TargetFramework>
    <PackageId>Fixture.Library</PackageId>
    <Version>1.0.0</Version>
    <ImplicitUsings>enable</ImplicitUsings>
  </PropertyGroup>
</Project>
"#
        ),
    )
    .unwrap();
    fs::write(
        library.join("Greeting.cs"),
        "namespace Fixture.Library;\npublic static class Greeting { public static string Message => \"nuget_native_interoperability\"; }\n",
    )
    .unwrap();
    fs::write(
        library.join("NuGet.config"),
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration><packageSources><clear /></packageSources></configuration>\n",
    )
    .unwrap();
    let mut restore = nuget_native_command(dotnet, home, tmp, cache);
    restore.current_dir(library).args([
        "restore",
        "Library.csproj",
        "--disable-build-servers",
        "--configfile",
        "NuGet.config",
        "-p:NuGetAudit=false",
    ]);
    nuget_native_success(restore, "offline library restore failed");
    let mut pack = nuget_native_command(dotnet, home, tmp, cache);
    pack.current_dir(library)
        .args([
            "pack",
            "Library.csproj",
            "--no-restore",
            "--disable-build-servers",
            "-c",
            "Release",
            "-o",
        ])
        .arg(feed)
        .arg("-p:NuGetAudit=false");
    nuget_native_success(pack, "offline library pack failed");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_tool(
    dotnet: &Path,
    home: &Path,
    tmp: &Path,
    cache: &Path,
    feed: &Path,
    project: &Path,
    framework: &str,
) {
    fs::write(
        project.join("hello.csproj"),
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>{framework}</TargetFramework>
    <PackAsTool>true</PackAsTool>
    <ToolCommandName>vpack-nuget-native</ToolCommandName>
    <AssemblyName>vpack-nuget-native</AssemblyName>
    <PackageId>Npack.Nuget.Native</PackageId>
    <Version>0.1.0</Version>
    <ImplicitUsings>enable</ImplicitUsings>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Fixture.Library" Version="1.0.0" />
  </ItemGroup>
</Project>
"#
        ),
    )
    .unwrap();
    fs::write(
        project.join("Program.cs"),
        "Console.WriteLine(Fixture.Library.Greeting.Message);\n",
    )
    .unwrap();
    fs::write(
        project.join("NuGet.config"),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration><packageSources><clear /><add key=\"local\" value=\"{}\" /></packageSources></configuration>\n",
            feed.display()
        ),
    )
    .unwrap();
    let mut restore = nuget_native_command(dotnet, home, tmp, cache);
    restore.current_dir(project).args([
        "restore",
        "hello.csproj",
        "--disable-build-servers",
        "--configfile",
        "NuGet.config",
        "-p:NuGetAudit=false",
    ]);
    nuget_native_success(restore, "offline fixture restore failed");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_fixture(
    dotnet: &Path,
    framework: &str,
) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let tmp = root.path().join("tmp");
    let cache = root.path().join("cache");
    let feed = root.path().join("feed");
    let library = root.path().join("library");
    let project = root.path().join("project");
    for directory in [&home, &tmp, &cache, &feed, &library, &project] {
        fs::create_dir_all(directory).unwrap();
    }
    nuget_native_library(dotnet, &home, &tmp, &cache, &feed, &library, framework);
    nuget_native_tool(dotnet, &home, &tmp, &cache, &feed, &project, framework);
    (root, project, cache)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_native_install(dotnet: &Path, root: &Path, project: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let install_home = root.join("install-home");
    let install_tmp = root.join("install-tmp");
    let install_packages = root.join("install-packages");
    let tools = root.join("tools");
    fs::create_dir_all(&install_home).unwrap();
    fs::create_dir_all(&install_tmp).unwrap();
    fs::create_dir_all(&install_packages).unwrap();
    let mut install = nuget_native_command(dotnet, &install_home, &install_tmp, &install_packages);
    install
        .current_dir(root)
        .args(["tool", "install", "--tool-path"])
        .arg(&tools)
        .arg("--add-source")
        .arg(root.join("dist"))
        .arg("--add-source")
        .arg(root.join("feed"))
        .arg("--configfile")
        .arg(project.join("NuGet.config"))
        .arg("npack.nuget.native")
        .args(["--version", "0.1.0"]);
    nuget_native_success(install, "local tool installation failed");
    let executable = tools.join("vpack-nuget-native");
    assert!(
        executable.is_file(),
        "tool command was not installed at the private path"
    );
    let run = Command::new(&executable)
        .env_clear()
        .env("PATH", nuget_native_path(dotnet))
        .env("DOTNET_ROOT", dotnet.parent().unwrap())
        .env("HOME", &install_home)
        .env("TMPDIR", &install_tmp)
        .output()
        .expect("installed tool must execute");
    assert!(
        run.status.success(),
        "installed tool failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(String::from_utf8_lossy(&run.stdout).contains("nuget_native_interoperability"));
    assert_ne!(
        fs::metadata(&executable).unwrap().permissions().mode() & 0o111,
        0
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires an explicit .NET SDK; run offline in an isolated network namespace"]
fn nuget_native_interoperability() {
    let (dotnet, framework) = nuget_native_dotnet();
    let (root, project, cache) = nuget_native_fixture(&dotnet, &framework);
    let before = nuget_tree(&project);
    fs::write(
        root.path().join("vpack.toml"),
        format!(
            "schema = 1\ndist = 'dist'\n[project]\nname = 'hello'\nversion = '0.1.0'\n[[package]]\nformat = 'nuget'\nartifacts = []\n[package.nuget]\nproject = 'project/hello.csproj'\nexecutable = '{}'\npackage_id = 'Npack.Nuget.Native'\npackages = '{}'\n",
            dotnet.display(),
            cache.display()
        ),
    )
    .unwrap();
    success(root.path(), &["package"]);
    assert_eq!(before, nuget_tree(&project));
    nuget_check_package(
        &root.path().join("dist/Npack.Nuget.Native.0.1.0.nupkg"),
        &framework,
    );
    nuget_native_install(&dotnet, root.path(), &project);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, current: &Path, values: &mut Vec<String>) {
        for entry in fs::read_dir(current).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if entry.file_type().unwrap().is_dir() {
                values.push(format!("{relative}/"));
                walk(root, &path, values);
            } else {
                values.push(relative);
            }
        }
    }
    let mut values = Vec::new();
    walk(root, root, &mut values);
    values.sort();
    values
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn nuget_check_package(package: &Path, framework: &str) {
    let file = fs::File::open(package).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut nuspec = String::new();
    archive
        .by_name("Npack.Nuget.Native.nuspec")
        .unwrap()
        .read_to_string(&mut nuspec)
        .unwrap();
    assert!(nuspec.contains("<id>Npack.Nuget.Native</id>"));
    assert!(nuspec.contains("<version>0.1.0</version>"));
    assert!(nuspec.contains("DotnetTool"));
    let mut settings = String::new();
    archive
        .by_name(&format!("tools/{framework}/any/DotnetToolSettings.xml"))
        .unwrap()
        .read_to_string(&mut settings)
        .unwrap();
    assert!(settings.contains("Command Name=\"vpack-nuget-native\""));
    for name in [
        format!("tools/{framework}/any/vpack-nuget-native.dll"),
        format!("tools/{framework}/any/vpack-nuget-native.runtimeconfig.json"),
        format!("tools/{framework}/any/Library.dll"),
    ] {
        assert!(archive.by_name(&name).is_ok(), "missing {name}");
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[test]
#[ignore = "requires Linux x86-64 and a .NET SDK; run explicitly"]
fn nuget_native_interoperability() {
    panic!("nuget native lane requires Linux x86-64");
}

#[test]
fn odin_matrix_native_packages_reject_before_effects() {
    for (format, metadata, diagnostic) in [
        (
            "deb",
            "architecture='amd64'\nmaintainer='Example'\ndescription='Example'",
            "Debian",
        ),
        (
            "rpm",
            "architecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'",
            "RPM",
        ),
        (
            "pacman",
            "architecture='x86_64'\ndescription='Example'",
            "pacman",
        ),
    ] {
        for command in ["build", "package"] {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir(dir.path().join("dist")).unwrap();
            fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
            fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
            let extra = format!(
                "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\nrebuild=true\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[artifact.build]\ntool='odin'\ndir='missing'\n[[package]]\nformat='{format}'\nartifacts=['app']\n[package.{format}]\n{metadata}"
            );
            fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
            let output = run(dir.path(), &[command]);
            assert!(!output.status.success());
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&matrix_native_error(diagnostic))
            );
            assert_eq!(
                fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                b"existing"
            );
            assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
            assert_eq!(
                fs::read(dir.path().join("dist/protected")).unwrap(),
                b"protected"
            );
        }
    }
}

#[cfg(unix)]
fn assert_js_matrix_packages(dir: &Path, format: &str) {
    assert!(dir.join("dist/hello-0.1.0-linux-x86_64.zip").is_file());
    assert!(fs::read_dir(dir.join("dist")).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == format)
    }));
}

#[cfg(unix)]
#[test]
fn bun_matrix_native_package_boundaries() {
    assert_js_matrix_native_package_boundaries("bun", "$4");
}

#[cfg(unix)]
#[test]
fn deno_matrix_native_package_boundaries() {
    assert_js_matrix_native_package_boundaries("deno", "$3");
}

#[cfg(unix)]
fn assert_js_matrix_native_package_boundaries(tool: &str, output_arg: &str) {
    use std::os::unix::fs::PermissionsExt;
    for (format, metadata, diagnostic) in [
        (
            "deb",
            "architecture='amd64'\nmaintainer='Example'\ndescription='Example'",
            "Debian",
        ),
        (
            "rpm",
            "architecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'",
            "RPM",
        ),
        (
            "pacman",
            "architecture='x86_64'\ndescription='Example'",
            "pacman",
        ),
    ] {
        for independent in [false, true] {
            for command in ["build", "package"] {
                if independent && format == "pacman" && command == "package" {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                let bin = dir.path().join("bin");
                fs::create_dir(&bin).unwrap();
                let builder = bin.join(tool);
                fs::write(
                    &builder,
                    format!(
                        "#!/bin/sh\nprintf invoked > invoked\nprintf built > \"{output_arg}\"\n"
                    ),
                )
                .unwrap();
                fs::set_permissions(&builder, fs::Permissions::from_mode(0o755)).unwrap();
                fs::create_dir(dir.path().join("dist")).unwrap();
                fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
                fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
                fs::write(dir.path().join("native-input"), b"native").unwrap();
                let input = if independent { "native" } else { "app" };
                let extra = format!(
                    "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='native'\npath='native-input'\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\nrebuild=true\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[artifact.build]\ntool='{tool}'\nentry='main.ts'\n[[package]]\nformat='{format}'\nartifacts=['{input}']\n[package.{format}]\n{metadata}\n[[package]]\nformat='zip'\nartifacts=['app']"
                );
                fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
                let path = format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                );
                let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
                    .current_dir(dir.path())
                    .env("PATH", path)
                    .arg(command)
                    .output()
                    .unwrap();
                if independent {
                    assert!(
                        output.status.success(),
                        "{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert!(dir.path().join("invoked").exists());
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"built"
                    );
                    if command == "package" {
                        assert_js_matrix_packages(dir.path(), format);
                    }
                } else {
                    assert!(!output.status.success());
                    assert!(
                        String::from_utf8_lossy(&output.stderr)
                            .contains(&matrix_native_error(diagnostic))
                    );
                    assert!(!dir.path().join("invoked").exists());
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"existing"
                    );
                    assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
                    assert_eq!(
                        fs::read(dir.path().join("dist/protected")).unwrap(),
                        b"protected"
                    );
                }
                assert_eq!(
                    fs::read(dir.path().join("native-input")).unwrap(),
                    b"native"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn dotnet_matrix_native_package_boundaries() {
    use std::os::unix::fs::PermissionsExt;

    for (format, metadata, diagnostic) in [
        (
            "deb",
            "architecture='amd64'\nmaintainer='Example'\ndescription='Example'",
            "Debian",
        ),
        (
            "rpm",
            "architecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'",
            "RPM",
        ),
        (
            "pacman",
            "architecture='x86_64'\ndescription='Example'",
            "pacman",
        ),
    ] {
        for independent in [false, true] {
            for command in ["build", "package"] {
                if independent && format == "pacman" && command == "package" {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                let bin = dir.path().join("bin");
                fs::create_dir(&bin).unwrap();
                let dotnet = bin.join("dotnet");
                fs::write(&dotnet, "#!/bin/sh\nprintf invoked > invoked\n/bin/mkdir -p \"$6\"\nprintf built > \"$6/app\"\n").unwrap();
                fs::set_permissions(&dotnet, fs::Permissions::from_mode(0o755)).unwrap();
                fs::create_dir(dir.path().join("dist")).unwrap();
                fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
                fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
                fs::write(dir.path().join("native-input"), b"native").unwrap();
                let input = if independent { "native" } else { "app" };
                let extra = format!(
                    "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='native'\npath='native-input'\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\nrebuild=true\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[artifact.build]\ntool='dotnet'\nmanifest_path='app.csproj'\n[[package]]\nformat='{format}'\nartifacts=['{input}']\n[package.{format}]\n{metadata}\n[[package]]\nformat='zip'\nartifacts=['app']"
                );
                fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
                let path = format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                );
                let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
                    .current_dir(dir.path())
                    .env("PATH", path)
                    .arg(command)
                    .output()
                    .unwrap();
                if independent {
                    assert!(
                        output.status.success(),
                        "{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert!(dir.path().join("invoked").exists());
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"built"
                    );
                    if command == "package" {
                        assert!(
                            dir.path()
                                .join("dist/hello-0.1.0-linux-x86_64.zip")
                                .is_file()
                        );
                        assert!(fs::read_dir(dir.path().join("dist")).unwrap().any(|entry| {
                            entry
                                .unwrap()
                                .path()
                                .extension()
                                .is_some_and(|ext| ext == format)
                        }));
                    }
                } else {
                    assert!(!output.status.success());
                    assert!(
                        String::from_utf8_lossy(&output.stderr)
                            .contains(&matrix_native_error(diagnostic))
                    );
                    assert!(!dir.path().join("invoked").exists());
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"existing"
                    );
                    assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
                    assert_eq!(
                        fs::read(dir.path().join("dist/protected")).unwrap(),
                        b"protected"
                    );
                }
                assert_eq!(
                    fs::read(dir.path().join("native-input")).unwrap(),
                    b"native"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn dotnet_matrix_maps_targets_rejects_companions_and_keeps_prebuilt() {
    use std::fmt::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let dotnet = bin.join("dotnet");
    fs::write(&dotnet, "#!/bin/sh\nout=$6\nrid=$8\n/bin/mkdir -p \"$out\"\ncase \"$rid\" in win-*) name=app.exe;; *) name=app;; esac\nprintf '%s\\n' \"$@\" > \"$out/$name\"\nif [ -f companion ]; then printf required > \"$out/data.json\"; fi\n").unwrap();
    fs::set_permissions(&dotnet, fs::Permissions::from_mode(0o755)).unwrap();
    let mut targets = String::new();
    for (os, arch) in [
        ("linux", "x86_64"),
        ("linux", "aarch64"),
        ("windows", "x86_64"),
        ("windows", "aarch64"),
        ("macos", "x86_64"),
        ("macos", "aarch64"),
    ] {
        write!(targets, "[[target]]\nos='{os}'\narch='{arch}'\n").unwrap();
    }
    fs::write(dir.path().join("vpack.toml"), config(&format!("{targets}[[artifact]]\nid='app'\npath='out/app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='dotnet'\nmanifest_path='app.csproj'\n[[package]]\nformat='zip'\nartifacts=['app']"))).unwrap();
    fs::create_dir(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("out/app-linux-x86_64"), b"prebuilt").unwrap();
    let run_with_fixture = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(action)
            .output()
            .unwrap()
    };
    let result = run_with_fixture("package");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read(dir.path().join("out/app-linux-x86_64")).unwrap(),
        b"prebuilt"
    );
    for (os, arch, rid) in [
        ("linux", "aarch64", "linux-arm64"),
        ("windows", "x86_64", "win-x64"),
        ("windows", "aarch64", "win-arm64"),
        ("macos", "x86_64", "osx-x64"),
        ("macos", "aarch64", "osx-arm64"),
    ] {
        let contents = fs::read_to_string(dir.path().join(format!("out/app-{os}-{arch}"))).unwrap();
        assert!(contents.contains(&format!("--runtime\n{rid}\n--self-contained\n-p:PublishSingleFile=true\n-p:IncludeNativeLibrariesForSelfExtract=true\n")));
        let publish_dir = contents.lines().nth(5).unwrap();
        let output = publish_dir.strip_suffix(".publish").unwrap();
        let builder: vaelpack_plan::Builder =
            serde_json::from_str(r#"{"tool":"dotnet","manifest_path":"app.csproj"}"#).unwrap();
        let target = vaelpack_plan::Target {
            os: os.into(),
            arch: arch.into(),
            abi: None,
        };
        let argv =
            vaelpack_plan::builder_argv_for_target(&builder, Path::new(output), Some(&target))
                .unwrap();
        assert_eq!(
            contents.lines().collect::<Vec<_>>(),
            argv[1..].iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert!(
            dir.path()
                .join(format!("dist/hello-0.1.0-{os}-{arch}.zip"))
                .exists()
        );
        let mut zip = zip::ZipArchive::new(
            fs::File::open(dir.path().join(format!("dist/hello-0.1.0-{os}-{arch}.zip"))).unwrap(),
        )
        .unwrap();
        assert_eq!(zip.len(), 1);
        let mut payload = String::new();
        zip.by_index(0)
            .unwrap()
            .read_to_string(&mut payload)
            .unwrap();
        assert_eq!(payload, contents);
    }
    fs::remove_file(dir.path().join("out/app-linux-aarch64")).unwrap();
    fs::write(dir.path().join("companion"), "").unwrap();
    let result = run_with_fixture("build");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("companion files"));
    assert!(!dir.path().join("out/app-linux-aarch64").exists());
}

#[test]
fn dotnet_matrix_rejects_invalid_target_and_override() {
    for extra in [
        "os='linux'\narch='x86_64'\nabi='musl'",
        "os='linux'\narch='riscv64'",
        "os='freebsd'\narch='x86_64'",
        "os='linux'\narch='x86_64'\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let override_target = if extra.ends_with('\n') {
            "\ntarget='linux-x64'"
        } else {
            ""
        };
        fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\n{extra}\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='dotnet'{override_target}"))).unwrap();
        assert!(!run(dir.path(), &["build"]).status.success());
        assert!(!dir.path().join("app-linux-x86_64").exists());
    }
}

#[cfg(unix)]
#[test]
fn dotnet_nonmatrix_target_override_fails_plan_and_build_before_builder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let dotnet = bin.join("dotnet");
    fs::write(&dotnet, "#!/bin/sh\nprintf invoked > builder-invoked\n").unwrap();
    fs::set_permissions(&dotnet, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        Command::new("/bin/sh")
            .arg(&dotnet)
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(dir.path().join("builder-invoked").exists());
    fs::remove_file(dir.path().join("builder-invoked")).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='app'\npath='app'\n[artifact.build]\ntool='dotnet'\ntarget='linux-x64'")).unwrap();
    for action in ["plan", "build"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(action)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("dotnet target override is unsupported")
        );
        assert!(!dir.path().join("builder-invoked").exists());
        assert!(!dir.path().join("app").exists());
    }
}

#[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn cargo_matrix_discovers_actual_binary_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='fixture-package'\nversion='0.1.0'\nedition='2021'\n[[bin]]\nname='different-name'\npath='src/main.rs'\n",
    )
    .unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'\nmanifest_path='Cargo.toml'\npackage='fixture-package'\n[[package]]\nformat='zip'\nartifacts=['app']")).unwrap();
    success(dir.path(), &["build"]);
    let artifact = dir.path().join("out/app-linux-x86_64");
    assert!(Command::new(&artifact).status().unwrap().success());
    success(dir.path(), &["package"]);
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .exists()
    );
}

#[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn cargo_matrix_reports_compiler_error_without_creating_artifact() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='broken-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("src/main.rs"),
        "fn main() { missing_matrix_function(); } // private source marker",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'\nmanifest_path='Cargo.toml'\npackage='broken-fixture'")).unwrap();
    let output = run(dir.path(), &["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("cannot find function `missing_matrix_function`"),
        "{stderr}"
    );
    assert!(
        stderr.contains("cargo exited with exit status:"),
        "{stderr}"
    );
    assert!(!stderr.contains("private source marker"), "{stderr}");
    assert!(!dir.path().join("out/app-linux-x86_64").exists());
}

#[test]
fn cargo_matrix_rejects_unsupported_abi_and_target_override() {
    for extra in [
        "[[target]]\nos='linux'\narch='x86_64'\nabi='musl'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'",
        "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'\ntarget='x86_64-unknown-linux-gnu'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
        assert!(!run(dir.path(), &["build"]).status.success());
        assert!(!dir.path().join("app-linux-x86_64").exists());
    }
}

#[cfg(unix)]
#[test]
fn zig_matrix_passes_literal_targets_and_preserves_prebuilt() {
    use std::fmt::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let zig = bin.join("zig");
    fs::write(
        &zig,
        "#!/bin/sh\nout=${4#-femit-bin=}\nprintf '%s\\n' \"$1\" \"$2\" \"$3\" \"$5\" \"$6\" \"$7\" > \"$out\"\n",
    )
    .unwrap();
    fs::set_permissions(&zig, fs::Permissions::from_mode(0o755)).unwrap();
    let mut targets = String::new();
    for (os, arch) in [
        ("linux", "x86_64"),
        ("linux", "aarch64"),
        ("windows", "x86_64"),
        ("windows", "aarch64"),
        ("macos", "x86_64"),
        ("macos", "aarch64"),
    ] {
        write!(targets, "[[target]]\nos='{os}'\narch='{arch}'\n").unwrap();
    }
    let extra = format!(
        "{targets}[[artifact]]\nid='app'\npath='out/app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='zig'\nentry='source; literal.zig'\n[[package]]\nformat='zip'\nartifacts=['app']"
    );
    fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
    fs::create_dir(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("out/app-linux-x86_64"), b"prebuilt").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("package")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(dir.path().join("out/app-linux-x86_64")).unwrap(),
        b"prebuilt"
    );
    for (os, arch, triple) in [
        ("linux", "aarch64", "aarch64-linux-gnu"),
        ("windows", "x86_64", "x86_64-windows-gnu"),
        ("windows", "aarch64", "aarch64-windows-gnu"),
        ("macos", "x86_64", "x86_64-macos"),
        ("macos", "aarch64", "aarch64-macos"),
    ] {
        assert_eq!(
            fs::read_to_string(dir.path().join(format!("out/app-{os}-{arch}"))).unwrap(),
            format!("build-exe\n-O\nReleaseSafe\n-target\n{triple}\nsource; literal.zig\n")
        );
        assert!(
            dir.path()
                .join(format!("dist/hello-0.1.0-{os}-{arch}.zip"))
                .exists()
        );
    }
    assert!(!dir.path().join("literal.zig").exists());
    fs::remove_file(dir.path().join("out/app-linux-x86_64")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("out/app-linux-x86_64")).unwrap(),
        "build-exe\n-O\nReleaseSafe\n-target\nx86_64-linux-gnu\nsource; literal.zig\n"
    );
}

#[cfg(unix)]
#[test]
fn zig_matrix_rejects_unsupported_targets_and_override_before_build() {
    use std::os::unix::fs::PermissionsExt;
    for (target, diagnostic) in [
        (
            "os='linux'\narch='x86_64'\nabi='musl'",
            "unsupported target linux/x86_64",
        ),
        (
            "os='linux'\narch='mips64'",
            "unsupported target linux/mips64",
        ),
        (
            "os='freebsd'\narch='x86_64'",
            "unsupported target freebsd/x86_64",
        ),
        (
            "os='linux'\narch='x86_64'",
            "zig target override is not supported for matrix artifacts",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let zig = bin.join("zig");
        fs::write(&zig, "#!/bin/sh\nprintf invoked > zig-invoked\n").unwrap();
        fs::set_permissions(&zig, fs::Permissions::from_mode(0o755)).unwrap();
        // Prove the marker fixture works, independently of npack's validation.
        assert!(
            Command::new(&zig)
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(dir.path().join("zig-invoked").exists());
        fs::remove_file(dir.path().join("zig-invoked")).unwrap();
        let override_target = if diagnostic.starts_with("zig target override") {
            "\ntarget='native'"
        } else {
            ""
        };
        let extra = format!(
            "[[target]]\n{target}\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='zig'\nentry='main.zig'{override_target}"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("build")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("vpack: {diagnostic}\n")
        );
        assert!(!dir.path().join("zig-invoked").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn zig_matrix_native_packages_reject_before_effects_and_independent_inputs_coexist() {
    use std::os::unix::fs::PermissionsExt;

    for (format, metadata, diagnostic, extension) in [
        (
            "deb",
            "architecture='amd64'\nmaintainer='Example'\ndescription='Example'",
            "Debian",
            "deb",
        ),
        (
            "rpm",
            "architecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'",
            "RPM",
            "rpm",
        ),
        (
            "pacman",
            "architecture='x86_64'\ndescription='Example'",
            "pacman",
            "pacman",
        ),
    ] {
        for independent in [false, true] {
            for command in ["build", "package"] {
                // Pacman packaging requires native makepkg; build still verifies coexistence.
                if independent && format == "pacman" && command == "package" {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                let bin = dir.path().join("bin");
                fs::create_dir(&bin).unwrap();
                let zig = bin.join("zig");
                fs::write(&zig, "#!/bin/sh\nprintf invoked > invoked\nout=${4#-femit-bin=}\nprintf built > \"$out\"\n").unwrap();
                fs::set_permissions(&zig, fs::Permissions::from_mode(0o755)).unwrap();
                fs::create_dir(dir.path().join("dist")).unwrap();
                fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
                fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
                fs::write(dir.path().join("native-input"), b"native").unwrap();
                let input = if independent { "native" } else { "app" };
                let extra = format!(
                    "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='native'\npath='native-input'\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\nrebuild=true\ndeb_architecture='amd64'\nrpm_architecture='x86_64'\npacman_architecture='x86_64'\n[artifact.build]\ntool='zig'\nentry='main.zig'\n[[package]]\nformat='{format}'\nartifacts=['{input}']\n[package.{extension}]\n{metadata}\n[[package]]\nformat='zip'\nartifacts=['app']"
                );
                fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
                let path = format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                );
                let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
                    .current_dir(dir.path())
                    .env("PATH", path)
                    .arg(command)
                    .output()
                    .unwrap();
                if independent {
                    assert!(
                        output.status.success(),
                        "{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"built"
                    );
                    assert!(dir.path().join("invoked").exists());
                    if command == "package" {
                        assert_js_matrix_packages(dir.path(), extension);
                    }
                } else {
                    assert!(!output.status.success());
                    assert!(
                        String::from_utf8_lossy(&output.stderr)
                            .contains(&matrix_native_error(diagnostic))
                    );
                    assert!(!dir.path().join("invoked").exists());
                    assert_eq!(
                        fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
                        b"existing"
                    );
                    assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
                }
                assert_eq!(
                    fs::read(dir.path().join("native-input")).unwrap(),
                    b"native"
                );
                assert_eq!(
                    fs::read(dir.path().join("dist/protected")).unwrap(),
                    b"protected"
                );
            }
        }
    }
}

#[test]
fn rpm_cargo_matrix_package_rejects_before_any_effects() {
    for command in ["build", "package"] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
        fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
        let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\nrebuild=true\nrpm_architecture='x86_64'\n[artifact.build]\ntool='cargo'\nmanifest_path='missing/Cargo.toml'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'";
        fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
        let result = run(dir.path(), &[command]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("rpm matrix package architecture assertion missing")
        );
        assert_eq!(
            fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
            b"existing"
        );
        assert_eq!(
            fs::read(dir.path().join("dist/protected")).unwrap(),
            b"protected"
        );
        assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
        assert!(!dir.path().join("target").exists());
    }
}

#[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn rpm_and_independent_cargo_matrix_artifacts_coexist() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='matrix-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(dir.path().join("rpm-input"), b"rpm input").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='rpm-input'\npath='rpm-input'\nrpm_architecture='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'\nmanifest_path='Cargo.toml'\n[[package]]\nformat='rpm'\nartifacts=['rpm-input']\n[package.rpm]\narchitecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'\n[[package]]\nformat='zip'\nartifacts=['app']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::read(dir.path().join("rpm-input")).unwrap(),
        b"rpm input"
    );
    assert!(dir.path().join("out/app-linux-x86_64").is_file());
    assert!(dir.path().join("dist/hello-0.1.0-1.x86_64.rpm").is_file());
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .is_file()
    );
}

#[test]
#[ignore = "requires native makepkg, fakeroot, and pacman; run explicitly"]
fn pacman_native_interoperability() {
    for tool in ["makepkg", "pacman", "fakeroot"] {
        let result = Command::new(tool).arg("--version").output();
        assert!(
            result.is_ok_and(|o| o.status.success()),
            "native interoperability requires {tool}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"fixture executable").unwrap();
    fs::write(dir.path().join("tool.la"), b"libtool fixture bytes").unwrap();
    fs::write(dir.path().join("matrix-linux-x86_64"), b"matrix").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='hello'\npacman_architecture='x86_64'\n[[artifact]]\nid='libtool'\npath='tool.la'\npacman_architecture='x86_64'\n[[artifact]]\nid='matrix'\npath='matrix-{os}-{arch}'\nmatrix=true\n[[package]]\nformat='pacman'\nartifacts=['app', 'libtool']\n[package.pacman]\narchitecture='x86_64'\ndescription=\"Example's executable\"\n[[package]]\nformat='zip'\nartifacts=['matrix']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("BUILDTOOL", "vpack-synthetic-buildtool-secret")
        .env("BUILDTOOLVER", "vpack-synthetic-version-secret")
        .env("PACKAGER", "vpack-synthetic-packager-secret")
        .arg("package")
        .output()
        .unwrap();
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .is_file()
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = dir.path().join("dist/hello-0.1.0-1-x86_64.pkg.tar.gz");
    let output = Command::new("pacman")
        .arg("-Qip")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Example's executable"));
    let file = fs::File::open(path).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut found = std::collections::HashMap::new();
    for item in archive.entries().unwrap() {
        let mut entry = item.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mode = entry.header().mode().unwrap();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        found.insert(path, (mode, data));
    }
    let info = String::from_utf8(found[".PKGINFO"].1.clone()).unwrap();
    assert!(info.contains("pkgver = 0.1.0-1\n"));
    assert!(info.contains("arch = x86_64\n"));
    assert!(info.contains("pkgdesc = Example's executable\n"));
    let buildinfo = String::from_utf8(found[".BUILDINFO"].1.clone()).unwrap();
    for marker in [
        "vpack-synthetic-buildtool-secret",
        "vpack-synthetic-version-secret",
        "vpack-synthetic-packager-secret",
    ] {
        assert!(!info.contains(marker));
        assert!(!buildinfo.contains(marker));
    }
    assert!(found.contains_key(".MTREE"));
    assert_eq!(found["usr/bin/hello"].0, 0o755);
    assert_eq!(found["usr/bin/hello"].1, b"fixture executable");
    assert_eq!(found["usr/bin/tool.la"].0, 0o755);
    assert_eq!(found["usr/bin/tool.la"].1, b"libtool fixture bytes");

    pacman_matrix_interoperability();
}

fn pacman_matrix_interoperability() {
    // Cross-target archives are inspected, not installed or executed.
    let dir = tempfile::tempdir().unwrap();
    for arch in ["x86_64", "aarch64"] {
        fs::write(
            dir.path().join(format!("app-linux-{arch}")),
            format!("payload-{arch}"),
        )
        .unwrap();
    }
    fs::write(dir.path().join("shared"), b"shared neutral payload").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='shared'\npath='shared'\npacman_target_neutral=true\npacman_architecture='any'\ndeb_target_neutral=true\ndeb_architecture='all'\nrpm_target_neutral=true\nrpm_architecture='noarch'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\ndeb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nrpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\n[artifact.pacman_architectures]\nlinux-x86_64='x86_64'\nlinux-aarch64='aarch64'\n[[package]]\nformat='pacman'\nartifacts=['app', 'shared']\n[package.pacman]\ndescription='Example'\n[package.pacman.architectures]\nlinux-x86_64='x86_64'\nlinux-aarch64='aarch64'\n[[package]]\nformat='deb'\nartifacts=['app','shared']\n[package.deb]\narchitectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer='Example'\ndescription='Example'\n[[package]]\nformat='rpm'\nartifacts=['app','shared']\n[package.rpm]\narchitectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\nrelease='1'\nlicense='MIT'\nsummary='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    for arch in ["x86_64", "aarch64"] {
        let path = dir
            .path()
            .join(format!("dist/hello-0.1.0-1-{arch}.pkg.tar.gz"));
        let output = Command::new("pacman")
            .arg("-Qip")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.starts_with("Architecture") && line.ends_with(arch))
        );
        let mut archive =
            tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(path).unwrap()));
        let mut info = String::new();
        let mut payload = Vec::new();
        let mut shared = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().into_owned();
            if path == Path::new(".PKGINFO") {
                entry.read_to_string(&mut info).unwrap();
            }
            if path == Path::new(&format!("usr/bin/app-linux-{arch}")) {
                entry.read_to_end(&mut payload).unwrap();
            }
            if path == Path::new("usr/bin/shared") {
                entry.read_to_end(&mut shared).unwrap();
            }
        }
        assert!(info.lines().any(|line| line == format!("arch = {arch}")));
        assert!(info.lines().any(|line| line == "pkgver = 0.1.0-1"));
        assert_eq!(payload, format!("payload-{arch}").as_bytes());
        assert_eq!(shared, b"shared neutral payload");
        let rpm = rpm::Package::open(
            dir.path()
                .join(format!("dist/hello-0.1.0-linux-{arch}.rpm")),
        )
        .unwrap();
        assert_eq!(rpm.metadata.get_arch().unwrap(), arch);
        let files: std::collections::HashMap<_, _> = rpm
            .files()
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                (
                    file.metadata.path().clone(),
                    file.content().unwrap().to_vec(),
                )
            })
            .collect();
        assert_eq!(
            files[Path::new(&format!("/usr/bin/app-linux-{arch}"))],
            format!("payload-{arch}").as_bytes()
        );
        assert_eq!(
            files[Path::new("/usr/bin/shared")],
            b"shared neutral payload"
        );
        let deb = dir
            .path()
            .join(format!("dist/hello-0.1.0-linux-{arch}.deb"));
        assert!(deb.is_file());
    }
}

#[test]
fn pacman_invalid_requests_and_aliases_fail_before_build() {
    for (architecture, description, path) in [
        ("aarch64", "Example", "missing"),
        ("x86_64", " bad", "missing"),
        ("x86_64", "Example", "dist/hello-0.1.0-1-x86_64.pkg.tar.gz"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "[[artifact]]\nid='app'\npath='{path}'\npacman_architecture='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\narchitecture='{architecture}'\ndescription='{description}'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn build_rejects_invalid_debian_metadata_before_running_builder() {
    for (artifact_arch, maintainer, diagnostic) in [
        (
            "arm64",
            "Example",
            "deb artifact architecture missing or mismatched",
        ),
        ("amd64", "", "invalid maintainer or description"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "[[artifact]]\nid='app'\npath='missing'\ndeb_architecture='{artifact_arch}'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='deb'\nartifacts=['app']\n[package.deb]\narchitecture='amd64'\nmaintainer='{maintainer}'\ndescription='Example'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["build"]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(diagnostic),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("missing").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn deb_package_is_world_readable_on_creation_and_replacement() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"first").unwrap();
    let extra = "[[artifact]]\nid='app'\npath='hello'\ndeb_architecture='amd64'\n[[package]]\nformat='deb'\nartifacts=['app']\n[package.deb]\narchitecture='amd64'\nmaintainer='Example'\ndescription='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let package = dir.path().join("dist/hello-0.1.0_amd64.deb");
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&package).unwrap().permissions().mode() & 0o777,
        0o644
    );
    fs::set_permissions(&package, fs::Permissions::from_mode(0o600)).unwrap();
    let previous = fs::read(&package).unwrap();
    fs::write(dir.path().join("hello"), b"second").unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::metadata(&package).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_ne!(fs::read(&package).unwrap(), previous);
}

#[test]
fn deb_and_matrix_coexist_and_collisions_fail_before_writes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("deb-input"), b"deb").unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"matrix").unwrap();
    let prefix = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='deb'\npath='deb-input'\ndeb_architecture='amd64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[[package]]\nformat='deb'\nartifacts=['deb']\n[package.deb]\narchitecture='amd64'\nmaintainer='Example'\ndescription='Example'\n[[package]]\nformat='zip'\nartifacts=['app']";
    fs::write(dir.path().join("vpack.toml"), config(prefix)).unwrap();
    success(dir.path(), &["package"]);
    let deb = dir.path().join("dist/hello-0.1.0_amd64.deb");
    let zip = dir.path().join("dist/hello-0.1.0-linux-x86_64.zip");
    assert!(deb.exists() && zip.exists());
    let original = fs::read(&deb).unwrap();

    let original_zip = fs::read(&zip).unwrap();
    let collision = prefix.replace(
        "path='deb-input'",
        "path='dist/hello-0.1.0-linux-x86_64.zip'",
    );
    let collision = format!(
        "{collision}\n[[artifact]]\nid='build'\npath='missing'\n[artifact.build]\ntool='command'\nargv='touch marker'"
    );
    fs::write(dir.path().join("vpack.toml"), config(&collision)).unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("duplicate artifact or package output path")
    );
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("missing").exists());
    assert_eq!(fs::read(&deb).unwrap(), original);
    assert_eq!(fs::read(&zip).unwrap(), original_zip);
}

#[test]
fn deb_matrix_artifacts_fail_explicitly_before_building() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\ndeb_architecture='amd64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='deb'\nartifacts=['app']\n[package.deb]\narchitecture='amd64'\nmaintainer='Example'\ndescription='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("deb matrix package architecture assertion missing")
    );
    assert!(!dir.path().join("marker").exists());
    assert_eq!(
        fs::read(dir.path().join("dist/protected")).unwrap(),
        b"protected"
    );
    assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
}

#[test]
fn gui_display_predicate_and_help() {
    use std::ffi::OsStr;
    #[cfg(not(windows))]
    {
        assert!(!vaelpack::display_available(None, Some(OsStr::new(""))));
        assert!(vaelpack::display_available(Some(OsStr::new(":1")), None));
        assert!(vaelpack::display_available(
            None,
            Some(OsStr::new("wayland-0"))
        ));
    }
    #[cfg(windows)]
    assert!(vaelpack::display_available(None, Some(OsStr::new(""))));
    let dir = tempfile::tempdir().unwrap();
    assert!(String::from_utf8_lossy(&success(dir.path(), &["--help"]).stdout).contains("gui"));
}

#[test]
fn gui_plan_view_contains_fixture_artifact_and_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vpack.toml");
    fs::write(&path, config("[[artifact]]\nid = 'gui-fixture'\npath = 'binary'\n[[package]]\nformat = 'zip'\nartifacts = ['gui-fixture']")).unwrap();
    let lines = vaelpack::plan_lines(&vaelpack_plan::load(&path).unwrap());
    assert!(lines.iter().any(|line| line == "gui-fixture: binary"));
    assert!(lines.iter().any(|line| line == "zip: implemented"));
}

#[cfg(unix)]
#[test]
fn gui_refuses_no_display_and_load_errors_include_path() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), config("")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .args(["gui"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("vpack: gui requires a display"));
    let output = run(dir.path(), &["gui", "--config", "missing.toml"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing.toml"));
}

#[test]
fn tui_refuses_piped_stdout_and_is_listed_in_help() {
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), &["tui"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("tui requires a terminal"));
    assert!(String::from_utf8_lossy(&success(dir.path(), &["--help"]).stdout).contains("tui"));
}

#[test]
fn tui_plan_view_contains_fixture_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vpack.toml");
    fs::write(&path, config("[[artifact]]\nid = 'fixture-id'\npath = 'binary'\n[[package]]\nformat = 'zip'\nartifacts = ['fixture-id']\n[[package]]\nformat = 'deb'\nartifacts = []")).unwrap();
    let plan = vaelpack_plan::load(&path).unwrap();
    let lines = vaelpack::plan_lines(&plan);
    assert!(lines.iter().any(|line| line == "fixture-id: binary"));
    assert!(lines.iter().any(|line| line == "zip: implemented"));
    assert!(lines.iter().any(|line| line == "deb: implemented"));
}

#[test]
fn tui_long_plan_scrolls_without_hiding_footer() {
    use ratatui::{Terminal, backend::TestBackend};
    use std::fmt::Write as _;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vpack.toml");
    let mut artifacts = String::new();
    for i in 0..10 {
        writeln!(
            artifacts,
            "[[artifact]]\nid = 'item-{i}'\npath = 'binary-{i}'"
        )
        .unwrap();
    }
    fs::write(&path, config(&artifacts)).unwrap();
    let plan = vaelpack_plan::load(&path).unwrap();
    let mut terminal = Terminal::new(TestBackend::new(60, 5)).unwrap();
    let mut scroll = 0;
    terminal
        .draw(|frame| vaelpack::render_plan(frame, &plan, "package failed", &mut scroll, 0))
        .unwrap();
    let first = terminal.backend().to_string();
    assert!(first.contains("hello 0.1.0"));
    assert!(first.contains("q: quit  p: package  r: reload"));
    assert!(first.contains("package failed"));
    scroll = 5;
    terminal
        .draw(|frame| vaelpack::render_plan(frame, &plan, "package failed", &mut scroll, 0))
        .unwrap();
    let second = terminal.backend().to_string();
    assert!(second.contains("item-4: binary-4"));
    assert!(!second.contains("hello 0.1.0"));
    assert!(second.contains("q: quit  p: package  r: reload"));
    assert!(second.contains("package failed"));

    let mut terminal = Terminal::new(TestBackend::new(16, 5)).unwrap();
    let mut screens = String::new();
    for footer_scroll in 0..16 {
        terminal
            .draw(|frame| {
                vaelpack::render_plan(
                    frame,
                    &plan,
                    "first error\nsecond error",
                    &mut scroll,
                    footer_scroll,
                );
            })
            .unwrap();
        screens.push_str(&terminal.backend().to_string());
    }
    for text in ["q:", "p:", "r:", "first error", "second error"] {
        assert!(screens.contains(text), "missing {text}");
    }
}
#[test]
fn toml_and_yaml_plan_match() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("a.toml"),
        config("[checksum]\nalgorithms = ['sha256']"),
    )
    .unwrap();
    fs::write(dir.path().join("a.yaml"), "schema: 1\ndist: dist\narch_preset: rust\nchecksum:\n  algorithms: [sha256]\nproject:\n  name: hello\n  version: 0.1.0\n").unwrap();
    let a = success(dir.path(), &["plan", "--config", "a.toml"]);
    let b = success(dir.path(), &["plan", "--config", "a.yaml"]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&a.stdout).unwrap(),
        serde_json::from_slice::<serde_json::Value>(&b.stdout).unwrap()
    );
}
#[test]
fn prebuilt_archives_checksums_and_publish() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"binary contents\n").unwrap();
    let cfg = config(
        "[checksum]\nalgorithms = ['sha1', 'sha256', 'sha384', 'sha512', 'sha3-256', 'sha3-512', 'blake2b', 'blake2s', 'blake3']\n[[artifact]]\nid = 'hello'\npath = 'hello'\n[artifact.build]\ntool = 'command'\nargv = 'false'\n[[package]]\nformat = 'tar.gz'\nartifacts = ['hello']\n[[package]]\nformat = 'zip'\nartifacts = ['hello']\n[[package]]\nformat = 'install.sh'\nartifacts = ['hello']\n[[package]]\nformat = 'install.ps1'\nartifacts = ['hello']",
    );
    fs::write(dir.path().join("vpack.toml"), cfg).unwrap();
    success(dir.path(), &["package"]);
    let dist = dir.path().join("dist");
    let tar = fs::File::open(dist.join("hello-0.1.0.tar.gz")).unwrap();
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(tar));
    let mut data = Vec::new();
    ar.entries()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, b"binary contents\n");
    let mut zip =
        zip::ZipArchive::new(fs::File::open(dist.join("hello-0.1.0.zip")).unwrap()).unwrap();
    let mut data = Vec::new();
    zip.by_name("hello")
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, b"binary contents\n");
    for (algorithm, sums) in [
        ("sha1", "SHA1SUMS"),
        ("sha256", "SHA256SUMS"),
        ("sha384", "SHA384SUMS"),
        ("sha512", "SHA512SUMS"),
        ("sha3-256", "SHA3-256SUMS"),
        ("sha3-512", "SHA3-512SUMS"),
        ("blake2b", "BLAKE2B-SUMS"),
        ("blake2s", "BLAKE2S-SUMS"),
        ("blake3", "BLAKE3SUMS"),
    ] {
        let text = fs::read_to_string(dist.join(sums)).unwrap();
        let expected = [
            "hello-0.1.0.tar.gz",
            "hello-0.1.0.zip",
            "hello",
            "install.sh",
            "install.ps1",
        ];
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), expected.len());
        for (line, name) in lines.iter().zip(expected) {
            let hash = vaelpack_checksum::hash(algorithm, &dist.join(name)).unwrap();
            assert_eq!(*line, format!("{hash}  {name}"));
        }
    }
    let ps = fs::read_to_string(dist.join("install.ps1")).unwrap();
    assert!(ps.contains("Copy-Item"));
    assert!(!ps.contains("http"));
    #[cfg(unix)]
    {
        let status = Command::new("bash")
            .arg(dist.join("install.sh"))
            .arg(dir.path().join("prefix"))
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            fs::read(dir.path().join("prefix/bin/hello")).unwrap(),
            b"binary contents\n"
        );
    }
    success(dir.path(), &["publish", "--to", "dir", "--out", "copy"]);
    assert_eq!(
        fs::read(dist.join("SHA256SUMS")).unwrap(),
        fs::read(dir.path().join("copy/SHA256SUMS")).unwrap()
    );
}

fn read_tar_format(path: &Path, format: &str) -> tar::Archive<Box<dyn Read>> {
    let input = fs::File::open(path).unwrap();
    let reader: Box<dyn Read> = match format {
        "tar" => Box::new(input),
        "tar.xz" => Box::new(xz2::read::XzDecoder::new(input)),
        "tar.zst" => Box::new(zstd::stream::read::Decoder::new(input).unwrap()),
        _ => panic!("unsupported test format"),
    };
    tar::Archive::new(reader)
}

#[test]
fn tar_formats_round_trip_and_checksums() {
    use std::fmt::Write as _;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("hello");
    fs::write(&artifact, b"executable contents\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&artifact, fs::Permissions::from_mode(0o751)).unwrap();
    let mut extra =
        String::from("[checksum]\nalgorithms=['sha256']\n[[artifact]]\nid='hello'\npath='hello'\n");
    for format in ["tar", "tar.xz", "tar.zst"] {
        writeln!(extra, "[[package]]\nformat='{format}'\nartifacts=['hello']").unwrap();
    }
    fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
    success(dir.path(), &["package"]);
    let sums = fs::read_to_string(dir.path().join("dist/SHA256SUMS")).unwrap();
    for format in ["tar", "tar.xz", "tar.zst"] {
        let name = format!("hello-0.1.0.{format}");
        let archive = dir.path().join("dist").join(&name);
        let mut ar = read_tar_format(&archive, format);
        let mut entries = ar.entries().unwrap();
        let mut entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap(), Path::new("hello"));
        assert!(entry.header().entry_type().is_file());
        #[cfg(unix)]
        assert_eq!(entry.header().mode().unwrap() & 0o777, 0o751);
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"executable contents\n");
        assert!(entries.next().is_none());
        let hash = vaelpack_checksum::hash("sha256", &archive).unwrap();
        assert!(sums.lines().any(|line| line == format!("{hash}  {name}")));
    }
}

#[cfg(unix)]
#[test]
fn tar_formats_follow_symlinks_to_regular_artifacts() {
    use std::fmt::Write as _;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("target"), b"linked contents").unwrap();
    symlink("target", dir.path().join("linked")).unwrap();
    let mut packages = String::new();
    for format in ["tar", "tar.xz", "tar.zst"] {
        writeln!(
            packages,
            "[[package]]\nformat='{format}'\nartifacts=['link']"
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[artifact]]\nid='link'\npath='linked'\n{packages}"
        )),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    for format in ["tar", "tar.xz", "tar.zst"] {
        let mut archive = read_tar_format(
            &dir.path().join(format!("dist/hello-0.1.0.{format}")),
            format,
        );
        let mut entries = archive.entries().unwrap();
        let mut entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap(), Path::new("linked"));
        assert!(entry.header().entry_type().is_file());
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"linked contents");
        assert!(entries.next().is_none());
    }
}

// Explicit lane: cargo test -p vpack --test release --all-features --locked
// tar_formats_native_interoperability -- --ignored --exact --nocapture.
// Requires working system tar with xz and zstd support, plus xz and zstd in PATH.
#[cfg(unix)]
#[test]
#[ignore = "requires working system tar, xz and zstd in PATH; run explicit interoperability lane"]
fn tar_formats_native_interoperability() {
    use std::os::unix::fs::PermissionsExt;

    for tool in ["tar", "xz", "zstd"] {
        let output = Command::new(tool)
            .arg("--version")
            .output()
            .unwrap_or_else(|error| panic!("required {tool} unavailable: {error}"));
        assert!(
            output.status.success(),
            "{tool} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("hello");
    fs::write(&artifact, b"native contents").unwrap();
    fs::set_permissions(&artifact, fs::Permissions::from_mode(0o751)).unwrap();
    for format in ["tar", "tar.xz", "tar.zst"] {
        let cfg = format!(
            "[[artifact]]\nid='hello'\npath='hello'\n[[package]]\nformat='{format}'\nartifacts=['hello']\n"
        );
        fs::write(dir.path().join("vpack.toml"), config(&cfg)).unwrap();
        success(dir.path(), &["package"]);
        let output_dir = dir.path().join(format!("extract-{format}"));
        fs::create_dir(&output_dir).unwrap();
        let output = Command::new("tar")
            // POSIX -p restores the archived mode rather than applying tar's umask.
            .arg("-xpf")
            .arg(dir.path().join(format!("dist/hello-0.1.0.{format}")))
            .arg("-C")
            .arg(&output_dir)
            .output()
            .expect("required tar unavailable");
        assert!(
            output.status.success(),
            "native extraction failed for {format}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(output_dir.join("hello")).unwrap(),
            b"native contents"
        );
        assert_eq!(
            fs::metadata(output_dir.join("hello"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o751
        );
    }
}

#[test]
fn tar_formats_reject_duplicate_outputs_before_packaging() {
    for format in ["tar", "tar.xz", "tar.zst"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("hello"), b"data").unwrap();
        let package = format!("[[package]]\nformat='{format}'\nartifacts=['hello']\n");
        let extra = format!("[[artifact]]\nid='hello'\npath='hello'\n{package}{package}");
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn tar_formats_matrix_outputs_and_preflight() {
    for format in ["tar", "tar.xz", "tar.zst"] {
        let dir = tempfile::tempdir().unwrap();
        let targets =
            "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n";
        let artifact = "[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n";
        let package = format!("[[package]]\nformat='{format}'\nartifacts=['app']\n");
        for (os, arch) in [("linux", "x86_64"), ("windows", "aarch64")] {
            fs::write(dir.path().join(format!("app-{os}-{arch}")), os).unwrap();
        }
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("{targets}{artifact}{package}")),
        )
        .unwrap();
        success(dir.path(), &["package"]);
        for (os, arch) in [("linux", "x86_64"), ("windows", "aarch64")] {
            let archive = dir
                .path()
                .join(format!("dist/hello-0.1.0-{os}-{arch}.{format}"));
            let mut ar = read_tar_format(&archive, format);
            let mut entries = ar.entries().unwrap();
            let mut entry = entries.next().unwrap().unwrap();
            assert_eq!(
                entry.path().unwrap(),
                Path::new(&format!("app-{os}-{arch}"))
            );
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents).unwrap();
            assert_eq!(contents, os.as_bytes());
            assert!(entries.next().is_none());
        }
        let collision = format!(
            "[[artifact]]\nid='collision'\npath='dist/hello-0.1.0-windows-aarch64.{format}'\n"
        );
        let builder = "[[artifact]]\nid='build'\npath='missing'\n[artifact.build]\ntool='command'\nargv='nonexistent-builder'\n";
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("{targets}{artifact}{collision}{builder}{package}")),
        )
        .unwrap();
        let protected = dir
            .path()
            .join(format!("dist/hello-0.1.0-windows-aarch64.{format}"));
        let before = fs::read(&protected).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("output destination aliases artifact")
        );
        assert_eq!(fs::read(&protected).unwrap(), before);
    }
}

#[cfg(not(unix))]
#[test]
fn tar_formats_matrix_package_prebuilt_on_non_unix() {
    for format in ["tar", "tar.xz", "tar.zst"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
        let extra = format!(
            "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[[package]]\nformat='{format}'\nartifacts=['app']\n"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        success(dir.path(), &["package"]);
        assert!(
            dir.path()
                .join(format!("dist/hello-0.1.0-linux-x86_64.{format}"))
                .exists()
        );
        assert_eq!(
            fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
            b"prebuilt"
        );
    }
}

#[test]
fn tar_formats_invalid_inputs_fail_before_build() {
    for format in ["tar", "tar.xz", "tar.zst"] {
        for invalid in [
            "[[artifact]]\nid='bad'\npath='../escape'\n",
            "[[artifact]]\nid='bad'\npath='first/app'\n[[artifact]]\nid='other'\npath='second/app'\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let builder = "[[artifact]]\nid='build'\npath='missing'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
            let ids = if invalid.contains("other") {
                "'bad','other'"
            } else {
                "'bad'"
            };
            let package = format!("[[package]]\nformat='{format}'\nartifacts=[{ids}]\n");
            fs::write(
                dir.path().join("vpack.toml"),
                config(&format!("{builder}{invalid}{package}")),
            )
            .unwrap();
            assert!(!run(dir.path(), &["package"]).status.success());
            assert!(!dir.path().join("marker").exists());
            assert!(!dir.path().join("dist").exists());
        }
    }
}
#[test]
fn command_builder_and_literal_arguments() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("$(touch marker)"), b"literal argument").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid = 'hello'\npath = 'artifact'\n[artifact.build]\ntool = 'command'\nargv = 'cp \"$(touch marker)\" {out}'\n[[package]]\nformat = 'zip'\nartifacts = ['hello']")).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::read(dir.path().join("artifact")).unwrap(),
        b"literal argument"
    );
    assert!(!dir.path().join("marker").exists());
}
#[test]
fn unsupported_features_fail() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(dir.path(), &["publish", "--to", "github"]);
    assert!(!result.status.success());
    let e = String::from_utf8(result.stderr).unwrap();
    assert!(e.contains("requires --owner"));
    let result = run(dir.path(), &["checksum", "--algorithm", "bad", "x"]);
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr).unwrap().contains("bad"));
    fs::write(
        dir.path().join("vpack.toml"),
        config("[[package]]\nformat = 'winget'\nartifacts = []"),
    )
    .unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    let e = String::from_utf8(result.stderr).unwrap();
    assert!(e.contains("winget") && e.contains("metadata"));
    for key in ["sign", "notarize", "sbom", "notify"] {
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("{key} = true")),
        )
        .unwrap();
        let result = run(dir.path(), &["plan"]);
        assert!(!result.status.success());
        assert!(String::from_utf8(result.stderr).unwrap().contains(key));
    }
}
#[cfg(feature = "quickjs")]
#[test]
fn javascript_changes_plan() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hook.js"), "function plan(input) { const p = JSON.parse(input); p.project.version = '2.0'; return JSON.stringify(p); }").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config("[script]\nengine = 'quickjs'\npath = 'hook.js'"),
    )
    .unwrap();
    let output = success(dir.path(), &["plan"]);
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["project"]["version"], "2.0");
}
#[test]
fn builder_arguments() {
    let cargo: vaelpack_plan::Builder = serde_json::from_str(
        r#"{"tool":"cargo","manifest_path":"Cargo.toml","package":"app","target":"target-triple"}"#,
    )
    .unwrap();
    assert_eq!(
        vaelpack_plan::builder_argv(&cargo, Path::new("out")).unwrap(),
        [
            "cargo",
            "build",
            "--release",
            "--manifest-path",
            "Cargo.toml",
            "-p",
            "app",
            "--target",
            "target-triple"
        ]
    );
    let dotnet: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"dotnet","manifest_path":"app.csproj"}"#).unwrap();
    let target = vaelpack_plan::Target {
        os: "windows".into(),
        arch: "aarch64".into(),
        abi: None,
    };
    assert_eq!(
        vaelpack_plan::builder_argv_for_target(&dotnet, Path::new("out"), Some(&target)).unwrap(),
        [
            "dotnet",
            "publish",
            "app.csproj",
            "-c",
            "Release",
            "-o",
            "out.publish",
            "--runtime",
            "win-arm64",
            "--self-contained",
            "-p:PublishSingleFile=true",
            "-p:IncludeNativeLibrariesForSelfExtract=true",
            "-p:DebugType=embedded"
        ]
    );
    let host = vaelpack_plan::Target {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        abi: None,
    };
    assert_eq!(
        vaelpack_plan::builder_argv(&dotnet, Path::new("out")).map_err(|e| e.to_string()),
        vaelpack_plan::builder_argv_for_target(&dotnet, Path::new("out"), Some(&host))
            .map_err(|e| e.to_string())
    );
    let invalid: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"dotnet","target":"linux-x64"}"#).unwrap();
    assert!(
        vaelpack_plan::builder_argv_for_target(&invalid, Path::new("out"), Some(&target)).is_err()
    );
    let go: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"go","package":"./cmd"}"#).unwrap();
    assert_eq!(
        vaelpack_plan::builder_argv(&go, Path::new("out")).unwrap(),
        ["go", "build", "-o", "out", "./cmd"]
    );
}

#[test]
fn checksum_matches_known_sha256() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input"), b"abc").unwrap();
    let result = success(dir.path(), &["checksum", "--algorithm", "sha256", "input"]);
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  input\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux with working prlimit and timeout; run the explicit resource-bound lane"]
fn checksum_native_bounded_memory() {
    let dir = tempfile::tempdir().unwrap();
    // Sparse 256 MiB input exceeds the child's 128 MiB address-space limit.
    fs::File::create(dir.path().join("input"))
        .unwrap()
        .set_len(256 * 1024 * 1024)
        .unwrap();
    let result = Command::new("timeout")
        .current_dir(dir.path())
        .args(["--signal=KILL", "120s", "prlimit", "--as=134217728", "--"])
        .arg(env!("CARGO_BIN_EXE_vpack"))
        .args(["checksum", "--algorithm", "sha256", "input"])
        .output()
        .expect("timeout must be installed and executable");
    assert!(
        result.status.success(),
        "resource-limited checksum failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    // SHA-256 of 256 MiB of zeros, independently generated with Python hashlib.
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "a6d72ac7690f53be6ae46ba88506bd97302a093f7108472bd9efc3cefda06484  input\n"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
#[ignore = "requires Linux with working prlimit and timeout; run the explicit resource-bound lane"]
fn checksum_native_bounded_memory() {
    panic!("checksum resource-bound lane requires Linux and working prlimit and timeout in PATH");
}

#[test]
fn rejects_unknown_fields_and_unsupported_builders() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("vpack.toml"), config("surprise = 1")).unwrap();
    let result = run(dir.path(), &["plan"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("surprise")
    );
    {
        let tool = "unknown-tool";
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!(
                "[[artifact]]\nid = 'a'\npath = 'missing'\n[artifact.build]\ntool = '{tool}'"
            )),
        )
        .unwrap();
        let result = run(dir.path(), &["build"]);
        assert!(!result.status.success());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(tool) && error.contains("not implemented"));
    }
}

#[cfg(not(feature = "quickjs"))]
#[test]
fn hook_requires_quickjs_feature() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config("[script]\nengine = 'quickjs'\npath = 'missing.js'"),
    )
    .unwrap();
    let output = run(dir.path(), &["plan"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("quickjs feature")
    );
}

#[test]
fn builder_output_path_contract() {
    let cases = [
        (r#"{"tool":"command","argv":"cp source {out}"}"#, "out"),
        (r#"{"tool":"go","package":"pkg"}"#, "out"),
        (r#"{"tool":"zig","entry":"main.zig"}"#, "-femit-bin=out"),
        (r#"{"tool":"odin","dir":"src"}"#, "-out:out"),
        (r#"{"tool":"cc","sources":["main.c"]}"#, "out"),
        (r#"{"tool":"deno","entry":"main.ts"}"#, "out"),
        (r#"{"tool":"bun","entry":"main.ts"}"#, "out"),
    ];
    for (json, output_arg) in cases {
        let builder: vaelpack_plan::Builder = serde_json::from_str(json).unwrap();
        assert!(
            vaelpack_plan::builder_argv(&builder, Path::new("out"))
                .unwrap()
                .iter()
                .any(|a| a == output_arg)
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("vpack.toml");
    let artifact = dir.path().join("artifact");
    // The no-op builder succeeds but does not create the expected file.
    fs::write(&config_path, format!("schema=1\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='a'\npath='{}'\n[artifact.build]\ntool='command'\nargv='true'\n", artifact.display())).unwrap();
    let plan = vaelpack_plan::load(&config_path).unwrap();
    let err = vaelpack_plan::build(&plan).unwrap_err();
    assert!(
        matches!(&err, vaelpack_plan::Error::MissingOutput { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(std::error::Error::source(&err).is_some());
    // A fixture copied to the exact same output path passes the post-build check.
    let fixture = dir.path().join("fixture");
    fs::write(&fixture, b"fixture").unwrap();
    fs::write(&config_path, format!("schema=1\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='a'\npath='{}'\n[artifact.build]\ntool='command'\nargv='cp {} {{out}}'\n", artifact.display(), fixture.display())).unwrap();
    let plan = vaelpack_plan::load(&config_path).unwrap();
    vaelpack_plan::build(&plan).unwrap();
    assert_eq!(fs::read(artifact).unwrap(), b"fixture");
}

#[test]
fn missing_builder_output_reports_cause_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("record.sh"),
        "printf '%s' \"$1\" > output-path\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config("[[artifact]]\nid = 'a'\npath = 'missing'\n[artifact.build]\ntool = 'command'\nargv = 'sh record.sh {out}'"),
    )
    .unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    let missing_path = fs::read_to_string(dir.path().join("output-path")).unwrap();
    assert!(
        stderr.contains(&format!(
            "vpack: builder command did not produce artifact: {missing_path}"
        )),
        "{stderr}"
    );
    let cause = fs::read(dir.path().join("absent")).unwrap_err();
    assert!(
        stderr.contains("vpack: caused by:") && stderr.contains(&cause.to_string()),
        "{stderr}"
    );
}

#[test]
fn errors_preserve_kind_path_and_source() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("missing.toml");
    let error = vaelpack_plan::load(&config_path).unwrap_err();
    assert!(
        matches!(&error, vaelpack_plan::Error::Io { path, source, .. } if path == &config_path && source.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(error.to_string().contains("missing.toml"));
    assert!(std::error::Error::source(&error).is_some());
    let artifact = dir.path().join("missing-binary");
    let error = vaelpack_archive::write(
        "zip",
        &dir.path().join("test.zip"),
        std::slice::from_ref(&artifact),
    )
    .unwrap_err();
    assert!(
        matches!(&error, vaelpack_archive::Error::Io { path, source, .. } if path == &artifact && source.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(error.to_string().contains("missing-binary"));
    assert!(std::error::Error::source(&error).is_some());
    let error = vaelpack_archive::write("deb", &dir.path().join("unused"), &[]).unwrap_err();
    assert!(matches!(
        error,
        vaelpack_archive::Error::UnsupportedFormat { .. }
    ));
    let error = vaelpack_archive::write("install.sh", &dir.path().join("unused"), &[]).unwrap_err();
    assert!(matches!(
        error,
        vaelpack_archive::Error::InvalidRequest { .. }
    ));
}

#[test]
fn deb_package_contains_control_and_executable_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"executable fixture").unwrap();
    let extra = "[[artifact]]\nid = 'app'\npath = 'hello'\ndeb_architecture = 'amd64'\n[[package]]\nformat = 'deb'\nartifacts = ['app']\n[package.deb]\narchitecture = 'amd64'\nmaintainer = 'Example Maintainer'\ndescription = 'Example package'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    let bytes = fs::read(dir.path().join("dist/hello-0.1.0_amd64.deb")).unwrap();
    assert_eq!(&bytes[..8], b"!<arch>\n");
    let mut offset = 8;
    let mut members = Vec::new();
    while offset < bytes.len() {
        let header = &bytes[offset..offset + 60];
        assert_eq!(&header[58..], b"`\n");
        let name = std::str::from_utf8(&header[..16]).unwrap().trim();
        let size: usize = std::str::from_utf8(&header[48..58])
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        offset += 60;
        members.push((name.to_owned(), bytes[offset..offset + size].to_vec()));
        offset += size + size % 2;
    }
    assert_eq!(
        members.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
        ["debian-binary", "control.tar.gz", "data.tar.gz"]
    );
    assert_eq!(members[0].1, b"2.0\n");
    let mut control = tar::Archive::new(flate2::read::GzDecoder::new(members[1].1.as_slice()));
    let mut entry = control.entries().unwrap().next().unwrap().unwrap();
    assert_eq!(entry.path().unwrap(), Path::new("control"));
    let mut text = String::new();
    entry.read_to_string(&mut text).unwrap();
    assert_eq!(
        text,
        "Package: hello\nVersion: 0.1.0\nArchitecture: amd64\nMaintainer: Example Maintainer\nDescription: Example package\n"
    );
    let mut data = tar::Archive::new(flate2::read::GzDecoder::new(members[2].1.as_slice()));
    let mut entry = data.entries().unwrap().next().unwrap().unwrap();
    assert_eq!(entry.path().unwrap(), Path::new("usr/bin/hello"));
    assert_eq!(entry.header().mode().unwrap(), 0o755);
    let mut content = Vec::new();
    entry.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"executable fixture");
}

#[test]
fn deb_rejects_invalid_metadata_and_duplicate_destinations() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"fixture").unwrap();
    for (architecture, maintainer, artifacts) in [
        ("AMD64", "Example", "'app'"),
        ("amd64", "", "'app'"),
        ("amd64", "Example", "'app', 'app'"),
    ] {
        let extra = format!(
            "[[artifact]]\nid = 'app'\npath = 'hello'\ndeb_architecture = 'amd64'\n[[package]]\nformat = 'deb'\nartifacts = [{artifacts}]\n[package.deb]\narchitecture = '{architecture}'\nmaintainer = '{maintainer}'\ndescription = 'example'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist/hello-0.1.0_amd64.deb").exists());
    }
}

#[test]
fn deb_architectures_are_distinct_and_targets_must_match() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("amd"), b"amd").unwrap();
    fs::write(dir.path().join("arm"), b"arm").unwrap();
    let prefix = "[[artifact]]\nid = 'a'\npath = 'amd'\ndeb_architecture = 'amd64'\n[[artifact]]\nid = 'b'\npath = 'arm'\ndeb_architecture = 'arm64'\n";
    let package = |id: &str, arch: &str| {
        format!(
            "[[package]]\nformat = 'deb'\nartifacts = ['{id}']\n[package.deb]\narchitecture = '{arch}'\nmaintainer = 'Example'\ndescription = 'Example'\n"
        )
    };
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{prefix}{}{}",
            package("a", "amd64"),
            package("b", "arm64")
        )),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    assert!(dir.path().join("dist/hello-0.1.0_amd64.deb").is_file());
    assert!(dir.path().join("dist/hello-0.1.0_arm64.deb").is_file());
    fs::remove_dir_all(dir.path().join("dist")).unwrap();
    for (id, arch) in [("a", "arm64"), ("a", "all"), ("a", "madeup")] {
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("{prefix}{}", package(id, arch))),
        )
        .unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist").exists());
    }
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "{prefix}{}{}",
            package("a", "amd64"),
            package("a", "amd64")
        )),
    )
    .unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert!(!dir.path().join("dist").exists());
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!(
            "[[artifact]]\nid = 'a'\npath = 'amd'\n{}",
            package("a", "amd64")
        )),
    )
    .unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
}

#[test]
fn deb_writer_preserves_outputs_on_failure_and_rejects_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    let output = dir.path().join("output.deb");
    fs::write(&input, b"input").unwrap();
    fs::write(&output, b"existing").unwrap();
    let metadata = vaelpack_archive::deb::Metadata {
        name: "hello",
        version: "1.0",
        architecture: "amd64",
        maintainer: "Example",
        description: "Example",
    };
    assert!(
        vaelpack_archive::deb::write(&output, &metadata, &[dir.path().join("missing")]).is_err()
    );
    assert_eq!(fs::read(&output).unwrap(), b"existing");
    assert!(vaelpack_archive::deb::write(&input, &metadata, std::slice::from_ref(&input)).is_err());
    assert_eq!(fs::read(&input).unwrap(), b"input");
    let hard = dir.path().join("hard.deb");
    fs::hard_link(&input, &hard).unwrap();
    assert!(vaelpack_archive::deb::write(&hard, &metadata, std::slice::from_ref(&input)).is_err());
    assert_eq!(fs::read(&input).unwrap(), b"input");
    #[cfg(unix)]
    {
        let link = dir.path().join("link.deb");
        std::os::unix::fs::symlink(&input, &link).unwrap();
        assert!(
            vaelpack_archive::deb::write(&link, &metadata, std::slice::from_ref(&input)).is_err()
        );
        assert_eq!(fs::read(&input).unwrap(), b"input");
    }
    vaelpack_archive::deb::write(&output, &metadata, &[input]).unwrap();
    assert!(fs::read(output).unwrap().starts_with(b"!<arch>\n"));
}

#[test]
fn deb_rejects_unrecognized_and_independent_architectures() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("binary"), b"fixture").unwrap();
    for arch in ["all", "madeup"] {
        let extra = format!(
            "[[artifact]]\nid = 'a'\npath = 'binary'\ndeb_architecture = '{arch}'\n[[package]]\nformat = 'deb'\nartifacts = ['a']\n[package.deb]\narchitecture = '{arch}'\nmaintainer = 'Example'\ndescription = 'Example'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn aliased_destinations_fail_before_writes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("binary"), b"fixture").unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    let first = dir.path().join("dist/hello-0.1.0_amd64.deb");
    let second = dir.path().join("dist/hello-0.1.0_arm64.deb");
    fs::write(&first, b"original").unwrap();
    fs::hard_link(&first, &second).unwrap();
    let extra = "[[artifact]]\nid = 'a'\npath = 'binary'\ndeb_architecture = 'amd64'\n[[artifact]]\nid = 'b'\npath = 'binary'\ndeb_architecture = 'arm64'\n[[package]]\nformat = 'deb'\nartifacts = ['a']\n[package.deb]\narchitecture = 'amd64'\nmaintainer = 'Example'\ndescription = 'Example'\n[[package]]\nformat = 'deb'\nartifacts = ['b']\n[package.deb]\narchitecture = 'arm64'\nmaintainer = 'Example'\ndescription = 'Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert_eq!(fs::read(first).unwrap(), b"original");
    assert_eq!(fs::read(second).unwrap(), b"original");
}

#[test]
fn release_rejects_deb_destination_aliasing_later_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    fs::create_dir(&dist).unwrap();
    fs::write(dir.path().join("first"), b"first input").unwrap();
    let output = dist.join("hello-0.1.0_amd64.deb");
    fs::write(&output, b"later input").unwrap();
    for variant in ["same", "hard", "symlink"] {
        let later = dir.path().join("later");
        if later.exists() {
            fs::remove_file(&later).unwrap();
        }
        let path = match variant {
            "same" => "dist/hello-0.1.0_amd64.deb",
            "hard" => {
                fs::hard_link(&output, &later).unwrap();
                "later"
            }
            "symlink" => {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(&output, &later).unwrap();
                    "later"
                }
                #[cfg(not(unix))]
                {
                    continue;
                }
            }
            _ => unreachable!(),
        };
        let extra = format!(
            "[[artifact]]\nid = 'first'\npath = 'first'\ndeb_architecture = 'amd64'\n[[artifact]]\nid = 'later'\npath = '{path}'\n[[artifact]]\nid = 'build'\npath = 'missing'\n[artifact.build]\ntool = 'command'\nargv = 'touch marker'\n[[package]]\nformat = 'deb'\nartifacts = ['first']\n[package.deb]\narchitecture = 'amd64'\nmaintainer = 'Example'\ndescription = 'Example'\n[[package]]\nformat = 'zip'\nartifacts = ['later']"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "{variant}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(if variant == "hard" && cfg!(unix) {
                "existing output has multiple hard links"
            } else {
                "output destination aliases artifact"
            }),
            "{variant}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read(&output).unwrap(), b"later input", "{variant}");
        assert_eq!(fs::read(dir.path().join("first")).unwrap(), b"first input");
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("missing").exists());
        assert!(!dist.join("hello-0.1.0.zip").exists());
    }
}

#[test]
fn checksum_and_installer_copy_aliases_fail_before_builder_runs() {
    for case in ["checksum", "installer"] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("app"), b"app").unwrap();
        let (name, extra) = if case == "checksum" {
            (
                "SHA256SUMS",
                "[checksum]\nalgorithms = ['sha256']\n[[package]]\nformat = 'zip'\nartifacts = ['app']",
            )
        } else {
            (
                "app",
                "[[package]]\nformat = 'install.sh'\nartifacts = ['app']",
            )
        };
        let collision = dir.path().join("dist").join(name);
        fs::write(&collision, b"protected").unwrap();
        let extra = format!(
            "{extra}\n[[artifact]]\nid = 'app'\npath = 'app'\n[[artifact]]\nid = 'protected'\npath = 'dist/{name}'\n[[artifact]]\nid = 'build'\npath = 'missing'\n[artifact.build]\ntool = 'command'\nargv = 'touch marker'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "{case}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("output destination aliases artifact"),
            "{case}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!dir.path().join("marker").exists(), "{case}");
        assert!(!dir.path().join("missing").exists(), "{case}");
        assert_eq!(fs::read(&collision).unwrap(), b"protected", "{case}");
        assert_eq!(fs::read(dir.path().join("app")).unwrap(), b"app");
    }
}

#[test]
fn installer_can_reuse_existing_artifact_in_dist() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/app"), b"already installed").unwrap();
    let extra = "[[artifact]]\nid = 'app'\npath = 'dist/app'\n[[package]]\nformat = 'install.sh'\nartifacts = ['app']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(
        fs::read(dir.path().join("dist/app")).unwrap(),
        b"already installed"
    );
    assert!(dir.path().join("dist/install.sh").exists());
}

#[cfg(unix)]
#[test]
fn matrix_go_builds_and_packages_target_specific_outputs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let go = bin.join("go");
    fs::write(
        &go,
        "#!/bin/sh\nprintf '%s/%s/%s' \"$GOOS\" \"$GOARCH\" \"$CGO_ENABLED\" > \"$3\"\n",
    )
    .unwrap();
    fs::set_permissions(&go, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\nrebuild=true\n[artifact.build]\ntool='go'\npackage='./cmd'\n[[package]]\nformat='zip'\nartifacts=['app']")).unwrap();
    fs::create_dir(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("out/app-linux-x86_64"), b"stale").unwrap();
    let run_with_path = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .args(args)
            .env("PATH", &bin)
            .output()
            .unwrap()
    };
    let plan = run_with_path(&["plan"]);
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(value["artifact"].as_array().unwrap().len(), 2);
    assert_eq!(value["package"].as_array().unwrap().len(), 2);
    let result = run_with_path(&["package"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (os, arch, expected) in [
        ("linux", "x86_64", "linux/amd64/0"),
        ("windows", "aarch64", "windows/arm64/0"),
    ] {
        assert_eq!(
            fs::read_to_string(dir.path().join(format!("out/app-{os}-{arch}"))).unwrap(),
            expected
        );
        let archive = dir.path().join(format!("dist/hello-0.1.0-{os}-{arch}.zip"));
        let mut zip = zip::ZipArchive::new(fs::File::open(archive).unwrap()).unwrap();
        let mut contents = String::new();
        zip.by_index(0)
            .unwrap()
            .read_to_string(&mut contents)
            .unwrap();
        assert_eq!(contents, expected);
    }
}

#[test]
fn matrix_rejects_unsafe_or_unsupported_requests_before_build() {
    let dir = tempfile::tempdir().unwrap();
    for extra in [
        "[[target]]\nos='linux'\narch='x86_64'\nabi='musl'\n[[artifact]]\nid='a'\npath='a-{os}-{arch}'\nmatrix=true",
        "[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='a'\npath='a-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='node'",
        "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='a'\npath='same'\nmatrix=true",
        "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='a'\npath='a-{os}-{arch}'\nmatrix=true",
        "[[artifact]]\nid='a'\npath='same'\n[[artifact]]\nid='b'\npath='same'",
        "[[package]]\nformat='zip'\nartifacts=[]\n[[package]]\nformat='zip'\nartifacts=[]",
    ] {
        fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "accepted {extra}");
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn hard_linked_outputs_and_symlinks_are_rejected_before_build() {
    use std::os::unix::fs::symlink;
    for case in [
        "matrix",
        "archive",
        "checksum",
        "installer",
        "symlink",
        "dangling",
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("prebuilt"), b"unchanged").unwrap();
        fs::write(
            dir.path().join("builder.sh"),
            "printf ran > marker\nprintf built > \"$1\"\n",
        )
        .unwrap();
        let prefix = "[[artifact]]\nid='built'\npath='built'\n[artifact.build]\ntool='command'\nargv='sh builder.sh {out}'\n[[artifact]]\nid='input'\npath='prebuilt'\n";
        let extra = match case {
            "matrix" => {
                fs::hard_link(
                    dir.path().join("prebuilt"),
                    dir.path().join("matrix-linux-x86_64"),
                )
                .unwrap();
                "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='matrix'\npath='matrix-{os}-{arch}'\nmatrix=true\nrebuild=true\n[artifact.build]\ntool='go'\npackage='.'\n".to_owned()
            }
            "archive" => {
                fs::hard_link(
                    dir.path().join("prebuilt"),
                    dir.path().join("dist/hello-0.1.0.zip"),
                )
                .unwrap();
                format!("{prefix}[[package]]\nformat='zip'\nartifacts=['input']\n")
            }
            "checksum" => {
                fs::hard_link(
                    dir.path().join("prebuilt"),
                    dir.path().join("dist/SHA256SUMS"),
                )
                .unwrap();
                format!(
                    "[checksum]\nalgorithms=['sha256']\n{prefix}[[package]]\nformat='zip'\nartifacts=['input']\n"
                )
            }
            "installer" => {
                fs::hard_link(
                    dir.path().join("prebuilt"),
                    dir.path().join("dist/prebuilt"),
                )
                .unwrap();
                format!("{prefix}[[package]]\nformat='install.sh'\nartifacts=['input']\n")
            }
            "symlink" => {
                symlink("../prebuilt", dir.path().join("dist/hello-0.1.0.zip")).unwrap();
                format!("{prefix}[[package]]\nformat='zip'\nartifacts=['input']\n")
            }
            "dangling" => {
                symlink("missing", dir.path().join("dist/hello-0.1.0.zip")).unwrap();
                format!("{prefix}[[package]]\nformat='zip'\nartifacts=['input']\n")
            }
            _ => unreachable!(),
        };
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "accepted {case}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains(if case == "symlink" || case == "dangling" {
                "symlink"
            } else {
                "hard links"
            }),
            "{case}: {stderr}"
        );
        assert!(
            !dir.path().join("marker").exists(),
            "built before rejecting {case}"
        );
        assert_eq!(fs::read(dir.path().join("prebuilt")).unwrap(), b"unchanged");
    }
}

#[cfg(unix)]
#[test]
fn output_ancestor_symlink_is_rejected_before_build() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("builder.sh"),
        "printf ran > marker\nprintf built > \"$1\"\n",
    )
    .unwrap();
    symlink(external.path(), dir.path().join("redirected")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(
            "[[artifact]]\nid='app'\npath='redirected/app'\nrebuild=true\n[artifact.build]\ntool='command'\nargv='sh builder.sh {out}'\n[[package]]\nformat='zip'\nartifacts=['app']",
        ),
    )
    .unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("symlink in output path"), "{stderr}");
    assert!(!dir.path().join("marker").exists(), "builder ran");
    assert!(
        !external.path().join("app").exists(),
        "builder wrote through the external symlink ancestor"
    );
}

#[test]
fn installer_copy_cannot_overwrite_another_prebuilt_artifact() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("source"), b"source").unwrap();
    fs::write(dir.path().join("dist/source"), b"other").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='a'\npath='source'\n[[artifact]]\nid='b'\npath='dist/source'\n[[package]]\nformat='install.sh'\nartifacts=['a']")).unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert_eq!(fs::read(dir.path().join("source")).unwrap(), b"source");
    assert_eq!(fs::read(dir.path().join("dist/source")).unwrap(), b"other");
    assert!(!dir.path().join("dist/install.sh").exists());
}

#[cfg(unix)]
#[test]
fn hard_linked_prebuilt_inputs_remain_usable_when_not_written() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("original"), b"prebuilt").unwrap();
    fs::hard_link(dir.path().join("original"), dir.path().join("input")).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='a'\npath='input'\n[artifact.build]\ntool='command'\nargv='false'\n[[package]]\nformat='zip'\nartifacts=['a']")).unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(fs::read(dir.path().join("original")).unwrap(), b"prebuilt");
    assert_eq!(fs::read(dir.path().join("input")).unwrap(), b"prebuilt");
}

#[cfg(unix)]
#[test]
fn matrix_preserves_prebuilt_and_includes_shared_input_in_each_archive() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"linux-prebuilt").unwrap();
    fs::write(dir.path().join("app-windows-aarch64"), b"windows-prebuilt").unwrap();
    fs::write(dir.path().join("LICENSE.txt"), b"shared").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='go'\npackage='.'\n[[artifact]]\nid='license'\npath='LICENSE.txt'\n[[package]]\nformat='zip'\nartifacts=['app','license']")).unwrap();
    success(dir.path(), &["package"]);
    for (os, arch) in [("linux", "x86_64"), ("windows", "aarch64")] {
        let mut archive = zip::ZipArchive::new(
            fs::File::open(dir.path().join(format!("dist/hello-0.1.0-{os}-{arch}.zip"))).unwrap(),
        )
        .unwrap();
        let mut binary = String::new();
        archive
            .by_name(&format!("app-{os}-{arch}"))
            .unwrap()
            .read_to_string(&mut binary)
            .unwrap();
        assert_eq!(binary, format!("{os}-prebuilt"));
        let mut license = String::new();
        archive
            .by_name("LICENSE.txt")
            .unwrap()
            .read_to_string(&mut license)
            .unwrap();
        assert_eq!(license, "shared");
    }
}

#[cfg(unix)]
#[test]
fn invalid_later_requests_fail_before_any_builder() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("builder.sh"),
        "printf ran > marker\nprintf output > \"$1\"\n",
    )
    .unwrap();
    let first = "[[artifact]]\nid='first'\npath='first'\n[artifact.build]\ntool='command'\nargv='sh builder.sh {out}'\n";
    for later in [
        "[[package]]\nformat='install.sh'\nartifacts=[]",
        "[[artifact]]\nid='second'\npath='second'\n[artifact.build]\ntool='go'",
        "[[package]]\nformat='install.sh'\nartifacts=['first','first']",
    ] {
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("{first}{later}")),
        )
        .unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "accepted {later}");
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("first").exists());
    }
}

#[cfg(unix)]
#[test]
fn symlinked_prebuilt_can_be_read_without_replacing_it() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("original"), b"prebuilt").unwrap();
    symlink("original", dir.path().join("input")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config("[[artifact]]\nid='a'\npath='input'\n[[package]]\nformat='zip'\nartifacts=['a']"),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    assert!(
        fs::symlink_metadata(dir.path().join("input"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(dir.path().join("original")).unwrap(), b"prebuilt");
}

#[cfg(unix)]
#[test]
fn installer_accepts_symlinked_prebuilt_without_overwriting_source() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("real"), b"prebuilt").unwrap();
    symlink("real", dir.path().join("app")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(
            "[[artifact]]\nid='a'\npath='app'\n[[package]]\nformat='install.sh'\nartifacts=['a']",
        ),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    assert_eq!(fs::read(dir.path().join("dist/app")).unwrap(), b"prebuilt");
    assert_eq!(fs::read(dir.path().join("real")).unwrap(), b"prebuilt");
    assert!(
        fs::symlink_metadata(dir.path().join("app"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(dir.path().join("dist/install.sh").is_file());
}

#[cfg(unix)]
#[test]
fn installer_rejects_symlinked_output_even_with_symlinked_input() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("real"), b"prebuilt").unwrap();
    symlink("real", dir.path().join("app")).unwrap();
    symlink("../real", dir.path().join("dist/app")).unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(
            "[[artifact]]\nid='a'\npath='app'\n[[package]]\nformat='install.sh'\nartifacts=['a']",
        ),
    )
    .unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("symlink"));
    assert_eq!(fs::read(dir.path().join("real")).unwrap(), b"prebuilt");
    assert!(!dir.path().join("dist/install.sh").exists());
}

#[cfg(windows)]
#[test]
fn windows_build_package_and_matrix_isolation() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("source"), b"fixture").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='a'\npath='built'\n[artifact.build]\ntool='command'\nargv='cmd /C copy source {out}'\n[[package]]\nformat='zip'\nartifacts=['a']")).unwrap();
    success(dir.path(), &["build"]);
    success(dir.path(), &["package"]);
    success(dir.path(), &["package"]);
    assert_eq!(fs::read(dir.path().join("built")).unwrap(), b"fixture");
    fs::write(dir.path().join("built-windows-x86_64"), b"payload-x86_64").unwrap();
    fs::write(dir.path().join("built-windows-aarch64"), b"payload-aarch64").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config("[[target]]\nos='windows'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='a'\npath='built-{os}-{arch}'\nmatrix=true\n[[package]]\nformat='zip'\nartifacts=['a']"),
    )
    .unwrap();
    success(dir.path(), &["package"]);
    for (arch, expected) in [
        ("x86_64", b"payload-x86_64".as_slice()),
        ("aarch64", b"payload-aarch64".as_slice()),
    ] {
        assert_eq!(
            fs::read(dir.path().join(format!("built-windows-{arch}"))).unwrap(),
            expected
        );
        let package = dir
            .path()
            .join(format!("dist/hello-0.1.0-windows-{arch}.zip"));
        assert!(package.exists());
        let mut archive = zip::ZipArchive::new(fs::File::open(package).unwrap()).unwrap();
        let mut contents = Vec::new();
        archive
            .by_name(&format!("built-windows-{arch}"))
            .unwrap()
            .read_to_end(&mut contents)
            .unwrap();
        assert_eq!(contents, expected);
    }

    #[cfg(feature = "quickjs")]
    {
        let script = tempfile::tempdir().unwrap();
        fs::write(script.path().join("vpack.js"), "export default defineConfig({ project: { name: 'hello', version: '0.1.0' }, dist: 'dist', targets: [{ os: 'windows', arch: 'amd64' }, { os: 'windows', arch: 'arm64' }], artifacts: [{ id: 'a', path: 'built-{os}-{arch}', matrix: true, build: { run(ctx) { ctx.writeText(ctx.output, `script-${ctx.target.arch}`); } } }], packages: [{ format: 'zip', artifacts: ['a'] }] });").unwrap();
        success(script.path(), &["build"]);
        success(script.path(), &["package"]);
        for arch in ["amd64", "arm64"] {
            let package = script
                .path()
                .join(format!("dist/hello-0.1.0-windows-{arch}.zip"));
            assert!(package.exists());
            let mut archive = zip::ZipArchive::new(fs::File::open(package).unwrap()).unwrap();
            let mut contents = String::new();
            archive
                .by_name(&format!("built-windows-{arch}"))
                .unwrap()
                .read_to_string(&mut contents)
                .unwrap();
            assert_eq!(contents, format!("script-{arch}"));
        }
    }

    let rejection = tempfile::tempdir().unwrap();
    fs::write(rejection.path().join("marker-source"), b"marker").unwrap();
    fs::write(rejection.path().join("app-windows-x86_64"), b"app-x86_64").unwrap();
    fs::write(rejection.path().join("app-windows-aarch64"), b"app-aarch64").unwrap();
    fs::write(
        rejection.path().join("vpack.toml"),
        config("[[target]]\nos='windows'\narch='x86_64'\n[[target]]\nos='windows'\narch='aarch64'\n[[artifact]]\nid='a'\npath='app-{os}-{arch}'\nmatrix=true\n[[artifact]]\nid='collision'\npath='dist/HELLO-0.1.0-windows-aarch64.zip'\n[artifact.build]\ntool='command'\nargv='cmd /C copy marker-source {out}'\n[[artifact]]\nid='build'\npath='marker.txt'\n[artifact.build]\ntool='command'\nargv='cmd /C copy marker-source {out}'\n[[package]]\nformat='zip'\nartifacts=['a']\n"),
    )
    .unwrap();
    let result = run(rejection.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("duplicate artifact or package output path")
    );
    assert!(!rejection.path().join("marker.txt").exists());
    assert!(!rejection.path().join("dist").exists());

    fs::write(rejection.path().join("vpack.toml"), config("[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='a'\npath='dist/App.zip'\n[artifact.build]\ntool='command'\nargv='cmd /C copy marker-source {out}'\n[[artifact]]\nid='b'\npath='dist/app.zip'\n[artifact.build]\ntool='command'\nargv='cmd /C copy marker-source {out}'\n")).unwrap();
    let result = run(rejection.path(), &["build"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("duplicate artifact output path"));
    assert!(!rejection.path().join("dist").exists());

    fs::write(rejection.path().join("vpack.toml"), config("[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='a'\npath='dist/app-ı.zip'\n")).unwrap();
    let result = run(rejection.path(), &["build"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("non-ASCII characters in Windows output paths are unsupported")
    );
    assert!(!rejection.path().join("dist").exists());
}

#[test]
fn nonmatrix_paths_can_use_parent_directories() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    fs::create_dir(&work).unwrap();
    fs::write(dir.path().join("input"), b"prebuilt").unwrap();
    fs::write(work.join("vpack.toml"), "schema=1\ndist='../dist'\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='app'\npath='../input'\n[[package]]\nformat='zip'\nartifacts=['app']\n").unwrap();
    success(&work, &["package"]);
    let mut archive =
        zip::ZipArchive::new(fs::File::open(dir.path().join("dist/app-1.zip")).unwrap()).unwrap();
    let mut data = String::new();
    archive
        .by_name("input")
        .unwrap()
        .read_to_string(&mut data)
        .unwrap();
    assert_eq!(data, "prebuilt");
}

#[cfg(unix)]
#[test]
fn nonmatrix_symlink_ancestors_are_rejected_before_build() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    symlink("real", dir.path().join("alias")).unwrap();
    fs::write(dir.path().join("real/input"), b"prebuilt").unwrap();
    fs::write(dir.path().join("vpack.toml"), "schema=1\ndist='alias/out'\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='app'\npath='alias/input'\n[[package]]\nformat='zip'\nartifacts=['app']\n").unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("symlink in output path"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!dir.path().join("real/out").exists());
    assert_eq!(
        fs::read(dir.path().join("real/input")).unwrap(),
        b"prebuilt"
    );

    fs::create_dir_all(dir.path().join("real/out")).unwrap();
    fs::write(dir.path().join("real/out/app-1.zip"), b"protected").unwrap();
    fs::write(dir.path().join("vpack.toml"), "schema=1\ndist='real/out'\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='app'\npath='real/out/app-1.zip'\n[[package]]\nformat='zip'\nartifacts=['app']\n").unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("duplicate artifact or package output path")
    );
    assert_eq!(
        fs::read(dir.path().join("real/out/app-1.zip")).unwrap(),
        b"protected"
    );
}

#[cfg(unix)]
#[test]
fn matrix_outputs_still_reject_parent_and_symlink_ancestors() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    symlink("real", dir.path().join("alias")).unwrap();
    for path in ["../app-{os}-{arch}", "alias/app-{os}-{arch}"] {
        fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='{path}'\nmatrix=true\n[artifact.build]\ntool='go'\npackage='.'"))).unwrap();
        let output = run(dir.path(), &["build"]);
        assert!(!output.status.success(), "accepted {path}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("parent components") || error.contains("symlink"),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn nonmatrix_parent_after_symlink_is_rejected_before_resolution() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("real/nested")).unwrap();
    symlink("real/nested", dir.path().join("alias")).unwrap();
    fs::write(dir.path().join("input"), b"prebuilt").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        "schema=1\ndist='alias/../dist'\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='app'\npath='input'\n[[package]]\nformat='zip'\nartifacts=['app']\n",
    )
    .unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("symlink in output path"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!dir.path().join("real/dist").exists());
    assert!(!dir.path().join("dist").exists());
    assert_eq!(fs::read(dir.path().join("input")).unwrap(), b"prebuilt");

    fs::create_dir(dir.path().join("dist")).unwrap();
    fs::write(dir.path().join("dist/app-1.zip"), b"protected").unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        "schema=1\ndist='real/../dist'\n[project]\nname='app'\nversion='1'\n[[artifact]]\nid='app'\npath='dist/app-1.zip'\n[[package]]\nformat='zip'\nartifacts=['app']\n",
    )
    .unwrap();
    let result = run(dir.path(), &["package"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("duplicate artifact or package output path")
    );
    assert_eq!(
        fs::read(dir.path().join("dist/app-1.zip")).unwrap(),
        b"protected"
    );
    assert_eq!(fs::read(dir.path().join("input")).unwrap(), b"prebuilt");
}

#[test]
fn rpm_contains_metadata_and_independently_extractable_executable() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"executable content").unwrap();
    let extra = "[[artifact]]\nid='app'\npath='hello'\nrpm_architecture='x86_64'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='2'\nlicense='MIT'\nsummary='Example'\nrequires=['glibc >= 2:2.34-1', 'libc.so.6()(64bit)', '/bin/sh', 'alpha = 1', 'beta < 2', 'gamma <= 3', 'delta > 4']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    let path = dir.path().join("dist/hello-0.1.0-2.x86_64.rpm");
    let pkg = rpm::Package::open(&path).unwrap();
    assert_eq!(pkg.metadata.get_name().unwrap(), "hello");
    assert_eq!(pkg.metadata.get_version().unwrap(), "0.1.0");
    assert_eq!(pkg.metadata.get_release().unwrap(), "2");
    assert_eq!(pkg.metadata.get_arch().unwrap(), "x86_64");
    assert_eq!(pkg.metadata.get_license().unwrap(), "MIT");
    assert_eq!(pkg.metadata.get_summary().unwrap(), "Example");
    let requirements = pkg.metadata.get_requires().unwrap();
    for expected in [
        rpm::Dependency::greater_eq("glibc", "2:2.34-1"),
        rpm::Dependency::any("libc.so.6()(64bit)"),
        rpm::Dependency::any("/bin/sh"),
        rpm::Dependency::eq("alpha", "1"),
        rpm::Dependency::less("beta", "2"),
        rpm::Dependency::less_eq("gamma", "3"),
        rpm::Dependency::greater("delta", "4"),
    ] {
        assert!(requirements.contains(&expected), "{requirements:?}");
    }
    if Command::new("bsdtar").arg("--version").output().is_ok() {
        let list = Command::new("bsdtar")
            .arg("-tvf")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            list.status.success(),
            "{}",
            String::from_utf8_lossy(&list.stderr)
        );
        let listing = String::from_utf8_lossy(&list.stdout);
        assert!(listing.contains("usr/bin/hello"), "{listing}");
        assert!(listing.contains("rwxr-xr-x"), "{listing}");
        let extracted = Command::new("bsdtar")
            .arg("-xOf")
            .arg(&path)
            .arg("./usr/bin/hello")
            .output()
            .unwrap();
        assert!(
            extracted.status.success(),
            "{}",
            String::from_utf8_lossy(&extracted.stderr)
        );
        assert_eq!(extracted.stdout, b"executable content");
    }
}

#[test]
fn rpm_malformed_requirements_fail_before_builder_or_output() {
    for requirement in [
        "",
        "bad name",
        "glibc >= ",
        "glibc != 1",
        "glibc >= 1 2",
        "glibc >= 1:2:3",
        "glibc >= 1-",
        "glibc >= 1-2-3",
        "libc.so.6(",
        "libc.so.6)",
        "/usr/../bin/sh",
        "rpmlib(Injected)",
        "glibc\\nInjected",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "[[artifact]]\nid='app'\npath='missing'\nrpm_architecture='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'\nrequires=[\"{requirement}\"]"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "{requirement:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("invalid runtime requirement"),
            "{requirement:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[test]
fn rpm_requirement_diagnostics_identify_item_and_reason_without_input() {
    for (requirement, reason) in [
        ("", "missing capability"),
        ("private!value", "invalid capability"),
        (
            "private >= ",
            "expected a capability or capability, operator, and EVR",
        ),
        ("private != 1", "unsupported comparison operator"),
        ("private >= bad:1", "invalid epoch, version, or release"),
        ("private\nvalue", "contains non-ASCII or control characters"),
        ("é", "contains non-ASCII or control characters"),
        (&"x".repeat(513), "exceeds 512 bytes"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let value = serde_json::to_string(requirement).unwrap();
        let extra = format!(
            "[[artifact]]\nid='app'\npath='missing'\nrpm_architecture='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'\nrequires=['safe', {value}]"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains(&format!("invalid runtime requirement 2 for rpm: {reason}")),
            "{stderr}"
        );
        assert!(!stderr.contains("private"), "{stderr}");
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

// Required native interoperability lane:
// cargo test -p vpack --test release --all-features --locked rpm_native_interoperability -- --ignored --exact
#[test]
#[ignore = "requires native rpm; run the explicit interoperability lane"]
fn rpm_native_interoperability() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"executable content").unwrap();
    let extra = "[[artifact]]\nid='app'\npath='hello'\nrpm_architecture='x86_64'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='2'\nlicense='MIT'\nsummary='Example'\nrequires=['glibc >= 2:2.34-1', 'libc.so.6()(64bit)', '/bin/sh']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["package"]);
    let path = dir.path().join("dist/hello-0.1.0-2.x86_64.rpm");
    let query = |args: &[&str]| {
        let output = Command::new("rpm")
            .args(args)
            .arg(&path)
            .output()
            .expect("native RPM interoperability lane requires the rpm executable in PATH");
        assert!(
            output.status.success(),
            "native rpm query failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let metadata = query(&[
        "-qp",
        "--queryformat",
        "%{NAME}|%{VERSION}|%{RELEASE}|%{ARCH}|%{LICENSE}|%{SUMMARY}",
    ]);
    assert_eq!(metadata, "hello|0.1.0|2|x86_64|MIT|Example");
    let requires = query(&["-qp", "--requires"]);
    for expected in ["glibc >= 2:2.34-1", "libc.so.6()(64bit)", "/bin/sh"] {
        assert!(requires.lines().any(|line| line == expected), "{requires}");
    }
    let files = query(&["-qp", "--list"]);
    assert!(
        files.lines().any(|line| line == "/usr/bin/hello"),
        "{files}"
    );
}

#[test]
fn rpm_rejects_invalid_before_building_and_preserves_aliases() {
    for (arch, release) in [("aarch64", "1"), ("x86_64", "bad/release"), ("noarch", "1")] {
        let dir = tempfile::tempdir().unwrap();
        let extra = format!(
            "[[artifact]]\nid='app'\npath='missing'\nrpm_architecture='{arch}'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='{release}'\nlicense='MIT'\nsummary='Example'"
        );
        fs::write(dir.path().join("vpack.toml"), config(&extra)).unwrap();
        assert!(!run(dir.path(), &["package"]).status.success());
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    let output = dir.path().join("output");
    fs::write(&input, b"input").unwrap();
    fs::write(&output, b"previous").unwrap();
    let metadata = vaelpack_archive::rpm::Metadata {
        name: "hello",
        version: "1",
        architecture: "x86_64",
        release: "1",
        license: "MIT",
        summary: "Example",
        requires: &[],
    };
    assert!(
        vaelpack_archive::rpm::write(&output, &metadata, &[dir.path().join("missing")]).is_err()
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous");
    assert!(vaelpack_archive::rpm::write(&input, &metadata, std::slice::from_ref(&input)).is_err());
    let hard = dir.path().join("hard");
    fs::hard_link(&input, &hard).unwrap();
    assert!(vaelpack_archive::rpm::write(&hard, &metadata, std::slice::from_ref(&input)).is_err());
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&input, &link).unwrap();
        assert!(
            vaelpack_archive::rpm::write(&link, &metadata, std::slice::from_ref(&input)).is_err()
        );
    }
    assert_eq!(fs::read(&input).unwrap(), b"input");
}

#[test]
fn rpm_rejects_later_artifact_output_alias_before_builder() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    let output = dir.path().join("dist/hello-0.1.0-1.x86_64.rpm");
    fs::write(&output, b"existing").unwrap();
    fs::hard_link(&output, dir.path().join("later")).unwrap();
    let extra = "[[artifact]]\nid='app'\npath='missing'\nrpm_architecture='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[artifact]]\nid='later'\npath='later'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitecture='x86_64'\nrelease='1'\nlicense='MIT'\nsummary='Example'\n[[package]]\nformat='zip'\nartifacts=['later']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    assert!(!run(dir.path(), &["package"]).status.success());
    assert!(!dir.path().join("marker").exists());
    assert_eq!(fs::read(output).unwrap(), b"existing");
}

#[test]
fn pacman_requires_makepkg_before_building() {
    let dir = tempfile::tempdir().unwrap();
    let extra = "[[artifact]]\nid='app'\npath='missing'\npacman_architecture='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\narchitecture='x86_64'\ndescription='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .arg("package")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot execute makepkg"));
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("dist").exists());
}

#[test]
fn pacman_matrix_assertions_and_targets_fail_before_build() {
    let base = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\nrebuild=true\n[artifact.pacman_architectures]\nlinux-x86_64='x86_64'\n[artifact.build]\ntool='command'\nargv='touch marker'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\ndescription='Example'\n[package.pacman.architectures]\nlinux-x86_64='x86_64'";
    let cases = [
        base.replace("linux-x86_64='x86_64'", "linux-x86_64='aarch64'"),
        base.replacen("linux-x86_64='x86_64'", "linux-x86_64='aarch64'", 1),
        base.replace(
            "linux-x86_64='x86_64'",
            "linux-x86_64='x86_64'\nlinux-arm64='aarch64'",
        ),
        base.replace("os='linux'", "os='windows'"),
        base.replace("arch='x86_64'", "arch='x86_64'\nabi='musl'"),
        base.replace("arch='x86_64'", "arch='arm64'"),
    ];
    for config_text in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("vpack.toml"), config(&config_text)).unwrap();
        for command in ["build", "package"] {
            assert!(!run(dir.path(), &[command]).status.success());
            assert!(!dir.path().join("marker").exists());
            assert!(!dir.path().join("dist").exists());
        }
    }
}

#[test]
fn pacman_cargo_matrix_package_rejects_before_any_effects() {
    for command in ["build", "package"] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join("dist/protected"), b"protected").unwrap();
        fs::write(dir.path().join("app-linux-x86_64"), b"existing").unwrap();
        let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\nrebuild=true\npacman_architecture='x86_64'\n[artifact.build]\ntool='cargo'\nmanifest_path='missing/Cargo.toml'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\narchitecture='x86_64'\ndescription='Example'";
        fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
        let result = run(dir.path(), &[command]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("pacman matrix package architecture assertion missing")
        );
        assert_eq!(
            fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
            b"existing"
        );
        assert_eq!(
            fs::read(dir.path().join("dist/protected")).unwrap(),
            b"protected"
        );
        assert_eq!(fs::read_dir(dir.path().join("dist")).unwrap().count(), 1);
        assert!(!dir.path().join("target").exists());
    }
}

#[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn pacman_and_independent_cargo_matrix_artifacts_coexist() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname='matrix-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(dir.path().join("pacman-input"), b"pacman input").unwrap();
    let extra = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='pacman-input'\npath='pacman-input'\npacman_architecture='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='cargo'\nmanifest_path='Cargo.toml'\n[[package]]\nformat='pacman'\nartifacts=['pacman-input']\n[package.pacman]\narchitecture='x86_64'\ndescription='Example'\n[[package]]\nformat='zip'\nartifacts=['app']";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    success(dir.path(), &["build"]);
    assert_eq!(
        fs::read(dir.path().join("pacman-input")).unwrap(),
        b"pacman input"
    );
    assert!(dir.path().join("out/app-linux-x86_64").is_file());
}

#[cfg(unix)]
#[test]
fn pacman_makepkg_failure_reports_status_without_exposing_output() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"binary").unwrap();
    let extra = "[[artifact]]\nid='app'\npath='hello'\npacman_architecture='x86_64'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\narchitecture='x86_64'\ndescription='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let shell = Command::new("sh")
        .args(["-c", "command -v sh"])
        .output()
        .unwrap();
    let shell = std::str::from_utf8(&shell.stdout).unwrap().trim();
    let fake = dir.path().join("makepkg");
    fs::write(&fake, format!("#!{shell}\nif [ \"$1\" = --version ]; then exit 0; fi\necho synthetic-private-marker >&2\nexit 42\n")).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .env_remove("VPACK_MAKEPKG_DIAGNOSTICS")
        .arg("package")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("synthetic-private-marker"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("42"), "{stderr}");
    assert!(!stderr.contains("synthetic-private-marker"));
    let detailed = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", dir.path())
        .env("VPACK_MAKEPKG_DIAGNOSTICS", "1")
        .arg("package")
        .output()
        .unwrap();
    assert!(!detailed.status.success());
    assert_eq!(detailed.stdout, [] as [u8; 0]);
    assert!(String::from_utf8_lossy(&detailed.stderr).contains("synthetic-private-marker"));
    assert!(String::from_utf8_lossy(&detailed.stderr).contains("42"));
    assert!(
        !dir.path()
            .join("dist/hello-0.1.0-1-x86_64.pkg.tar.gz")
            .exists()
    );
}

#[test]
fn pacman_error_keeps_sensitive_diagnostics_out_of_app_status() {
    let error = vaelpack_plan::Error::MakepkgFailed {
        code: Some(42),
        diagnostics: Some(b"synthetic-private-marker".to_vec()),
    };
    let status = error.to_string();
    assert!(status.contains("42"));
    assert!(!status.contains("synthetic-private-marker"));
    assert_eq!(
        error.makepkg_diagnostics(),
        Some(b"synthetic-private-marker".as_slice())
    );
}

#[test]
fn bun_matrix_argv_and_validation() {
    for (tool, targets) in [(
        "bun",
        [
            "bun-linux-x64",
            "bun-linux-arm64",
            "bun-windows-x64",
            "bun-windows-arm64",
            "bun-darwin-x64",
            "bun-darwin-arm64",
        ],
    )] {
        let builder: vaelpack_plan::Builder = serde_json::from_str(&format!(
            r#"{{"tool":"{tool}","entry":"source; literal.ts"}}"#
        ))
        .unwrap();
        for ((os, arch), expected) in [
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("macos", "x86_64"),
            ("macos", "aarch64"),
        ]
        .into_iter()
        .zip(targets)
        {
            let target = vaelpack_plan::Target {
                os: os.into(),
                arch: arch.into(),
                abi: None,
            };
            let argv = vaelpack_plan::builder_argv_for_target(
                &builder,
                Path::new("out; literal.exe"),
                Some(&target),
            )
            .unwrap();
            assert_eq!(
                &argv[argv.len() - 3..],
                &["--target", expected, "source; literal.ts"]
            );
            assert!(argv.contains(&"out; literal.exe".to_owned()));
        }
        let dir = tempfile::tempdir().unwrap();
        for (target, extra, path) in [
            (
                "os='linux'\narch='x86_64'\nabi='musl'",
                "",
                "app-{os}-{arch}",
            ),
            (
                "os='linux'\narch='x86_64'",
                "\ntarget='override'",
                "app-{os}-{arch}",
            ),
            ("os='windows'\narch='x86_64'", "", "app-{os}-{arch}"),
        ] {
            fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\n{target}\n[[artifact]]\nid='app'\npath='{path}'\nmatrix=true\n[artifact.build]\ntool='{tool}'\nentry='missing.ts'{extra}"))).unwrap();
            for action in ["plan", "build"] {
                let output = run(dir.path(), &[action]);
                assert!(!output.status.success());
                assert!(!dir.path().join("dist").exists());
            }
        }
    }
}

#[test]
fn bun_matrix_reuses_prebuilt_without_builder() {
    {
        let tool = "bun";
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
        fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='{tool}'\nentry='missing.ts'\n[[package]]\nformat='zip'\nartifacts=['app']"))).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", "")
            .arg("package")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
            b"prebuilt"
        );
        assert!(
            dir.path()
                .join("dist/hello-0.1.0-linux-x86_64.zip")
                .exists()
        );
    }
}

#[cfg(unix)]
#[test]
fn bun_windows_matrix_rejects_uppercase_extension_before_builder() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let bun = bin.join("bun");
    fs::write(&bun, "#!/bin/sh\nprintf invoked > marker\n").unwrap();
    fs::set_permissions(&bun, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}.EXE'\nmatrix=true\n[artifact.build]\ntool='bun'\nentry='app.ts'\n")).unwrap();
    for action in ["plan", "build"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(action)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "vpack: Bun Windows matrix output requires an .exe extension\n"
        );
        assert!(!dir.path().join("marker").exists());
    }
}

#[cfg(unix)]
#[test]
fn bun_matrix_cli_passes_literal_arguments_and_saves_output() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = dir.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let index = args.iter().position(|arg| arg == "--outfile").unwrap();
    std::fs::write(&args[index + 1], args.join("\n")).unwrap();
}"#,
    )
    .unwrap();
    let compiled = Command::new("rustc")
        .args(["--edition=2021", "-o"])
        .arg(bin.join("bun"))
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='aarch64'\n[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch};touch marker.exe'\nmatrix=true\n[artifact.build]\ntool='bun'\nentry='source;touch marker'\n")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (os, arch, target) in [
        ("linux", "aarch64", "bun-linux-arm64"),
        ("windows", "x86_64", "bun-windows-x64"),
    ] {
        let output = fs::read_to_string(
            dir.path()
                .join(format!("out/app-{os}-{arch};touch marker.exe")),
        )
        .unwrap();
        let args: Vec<_> = output.lines().collect();
        assert_eq!(args.len(), 7);
        assert_eq!(&args[..3], &["build", "--compile", "--outfile"]);
        assert!(
            args[3].ends_with(&format!("app-{os}-{arch};touch marker.exe")),
            "unexpected builder output filename"
        );
        assert_eq!(&args[4..], &["--target", target, "source;touch marker"]);
    }
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("marker.exe").exists());
}

#[test]
#[ignore = "requires Linux x86-64 and VPACK_TEST_BUN_BINARY; run the explicit interoperability lane"]
fn bun_matrix_native_interoperability() {
    assert!(
        std::env::consts::OS == "linux" && std::env::consts::ARCH == "x86_64",
        "Bun native interoperability requires Linux x86-64"
    );
    let bun = std::env::var_os("VPACK_TEST_BUN_BINARY")
        .expect("set VPACK_TEST_BUN_BINARY to an absolute path to the Bun executable");
    assert!(
        Path::new(&bun).is_absolute() && Path::new(&bun).is_file(),
        "VPACK_TEST_BUN_BINARY must be an absolute path to a Bun executable"
    );
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("source; literal.ts"),
        "console.log('offline fixture');\n",
    )
    .unwrap();
    let builder: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"bun","entry":"source; literal.ts"}"#).unwrap();
    let target = vaelpack_plan::Target {
        os: "linux".into(),
        arch: "x86_64".into(),
        abi: None,
    };
    let argv =
        vaelpack_plan::builder_argv_for_target(&builder, Path::new("app"), Some(&target)).unwrap();
    let result = Command::new(&bun)
        .current_dir(dir.path())
        .args(&argv[1..argv.len() - 1])
        .arg(format!(
            "--compile-executable-path={}",
            Path::new(&bun).display()
        ))
        .arg(&argv[argv.len() - 1])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(dir.path().join("app")).unwrap();
    assert_eq!(&bytes[..5], b"\x7fELF\x02");
    assert_eq!(&bytes[18..20], &[62, 0]);
    let output = Command::new(dir.path().join("app")).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"offline fixture\n");
}

#[cfg(unix)]
#[test]
fn odin_matrix_cli_targets_prebuilt_and_rejections() {
    use std::fmt::Write;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = dir.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = args.iter().find_map(|arg| arg.strip_prefix("-out:")).unwrap();
    std::fs::write(output, args.join("\n")).unwrap();
}"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "-o"])
            .arg(bin.join("odin"))
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    let targets = [
        ("linux", "x86_64", "linux_amd64"),
        ("linux", "aarch64", "linux_arm64"),
        ("macos", "x86_64", "darwin_amd64"),
        ("macos", "aarch64", "darwin_arm64"),
    ];
    let mut entries = String::new();
    for (os, arch, _) in targets {
        write!(entries, "[[target]]\nos='{os}'\narch='{arch}'\n").unwrap();
    }
    let artifact = "[[artifact]]\nid='app'\npath='out/app-{os}-{arch};touch marker'\nmatrix=true\n[artifact.build]\ntool='odin'\ndir='source;touch marker'\n";
    fs::write(
        dir.path().join("vpack.toml"),
        config(&format!("{entries}{artifact}")),
    )
    .unwrap();
    fs::create_dir(dir.path().join("out")).unwrap();
    fs::write(
        dir.path().join("out/app-linux-x86_64;touch marker"),
        b"prebuilt",
    )
    .unwrap();
    let run_build = || {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("build")
            .output()
            .unwrap()
    };
    let result = run_build();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read(dir.path().join("out/app-linux-x86_64;touch marker")).unwrap(),
        b"prebuilt"
    );
    for (os, arch, target) in targets.into_iter().skip(1) {
        let text = fs::read_to_string(dir.path().join(format!("out/app-{os}-{arch};touch marker")))
            .unwrap();
        let args: Vec<_> = text.lines().collect();
        assert_eq!(args.len(), 5);
        assert_eq!(&args[..2], &["build", "source;touch marker"]);
        assert!(args[2].starts_with("-out:"));
        assert_eq!(args[3], "-o:speed");
        assert_eq!(args[4], format!("-target:{target}"));
    }
    assert!(!dir.path().join("marker").exists());
}

#[cfg(all(unix, not(target_os = "windows")))]
#[test]
fn odin_windows_cross_target_reuses_prebuilt_but_refuses_build() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = dir.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() { std::fs::write("marker", b"invoked").unwrap(); }"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "-o"])
            .arg(bin.join("odin"))
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(bin.join("odin"))
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    fs::remove_file(dir.path().join("marker")).unwrap();
    let extra = "[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='odin'\ndir='src'\n[[package]]\nformat='zip'\nartifacts=['app']\n";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    let run = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(action)
            .output()
            .unwrap()
    };
    assert!(run("plan").status.success());
    let missing = run("build");
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr)
            .contains("Odin Windows cross-compilation is unsupported")
    );
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("app-windows-x86_64").exists());
    fs::write(dir.path().join("app-windows-x86_64"), b"prebuilt").unwrap();
    let packaged = run("package");
    assert!(
        packaged.status.success(),
        "{}",
        String::from_utf8_lossy(&packaged.stderr)
    );
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-windows-x86_64.zip")
            .is_file()
    );
    assert_eq!(
        fs::read(dir.path().join("app-windows-x86_64")).unwrap(),
        b"prebuilt"
    );
    assert!(!dir.path().join("marker").exists());
    fs::write(
        dir.path().join("vpack.toml"),
        config(&extra.replace("matrix=true", "matrix=true\nrebuild=true")),
    )
    .unwrap();
    let rebuilt = run("build");
    assert!(!rebuilt.status.success());
    assert!(
        String::from_utf8_lossy(&rebuilt.stderr)
            .contains("Odin Windows cross-compilation is unsupported")
    );
    assert!(!dir.path().join("marker").exists());
    assert_eq!(
        fs::read(dir.path().join("app-windows-x86_64")).unwrap(),
        b"prebuilt"
    );
    let builder: vaelpack_plan::Builder =
        serde_json::from_str(r#"{"tool":"odin","dir":"src"}"#).unwrap();
    let target = vaelpack_plan::Target {
        os: "windows".into(),
        arch: "x86_64".into(),
        abi: None,
    };
    assert!(
        vaelpack_plan::builder_argv_for_target(&builder, Path::new("out"), Some(&target)).is_err()
    );
}

#[test]
fn odin_matrix_rejects_invalid_targets_before_effects() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = "[[artifact]]\nid='app'\npath='out/app-{os}-{arch};touch marker'\nmatrix=true\n[artifact.build]\ntool='odin'\ndir='source;touch marker'\n";
    for (target, extra, message) in [
        (
            "os='windows'\narch='aarch64'",
            "",
            "unsupported Odin matrix target",
        ),
        (
            "os='linux'\narch='x86_64'\nabi='musl'",
            "",
            "unsupported target",
        ),
        (
            "os='linux'\narch='x86_64'",
            "target='native'\n",
            "Odin target override",
        ),
    ] {
        fs::write(
            dir.path().join("vpack.toml"),
            config(&format!("[[target]]\n{target}\n{artifact}{extra}")),
        )
        .unwrap();
        for action in ["plan", "build"] {
            let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
                .current_dir(dir.path())
                .env("PATH", "")
                .arg(action)
                .output()
                .unwrap();
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains(message));
            assert!(!dir.path().join("out").exists());
        }
    }
}

#[test]
#[ignore = "requires installed Odin; run explicit native interoperability lane"]
fn odin_matrix_native_interoperability() {
    assert_eq!(std::env::consts::OS, "linux");
    assert_eq!(std::env::consts::ARCH, "x86_64");
    let binary = std::env::var_os("VPACK_TEST_ODIN_BINARY")
        .expect("set VPACK_TEST_ODIN_BINARY to the absolute Odin executable path");
    let binary = Path::new(&binary);
    assert!(binary.is_absolute() && binary.is_file());
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(binary, bin.join("odin")).unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/main.odin"),
        "package main\nmain :: proc() {}\n",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='odin'\ndir='src'\n[[package]]\nformat='zip'\nartifacts=['app']")).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", path)
        .arg("package")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        Command::new(dir.path().join("out/app-linux-x86_64"))
            .status()
            .unwrap()
            .success()
    );
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .is_file()
    );
}

#[test]
fn deno_matrix_argv_and_validation() {
    for (tool, targets) in [(
        "deno",
        [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
            "x86_64-apple-darwin",
            "aarch64-apple-darwin",
        ],
    )] {
        let builder: vaelpack_plan::Builder = serde_json::from_str(&format!(
            r#"{{"tool":"{tool}","entry":"source; literal.ts"}}"#
        ))
        .unwrap();
        for ((os, arch), expected) in [
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("macos", "x86_64"),
            ("macos", "aarch64"),
        ]
        .into_iter()
        .zip(targets)
        {
            let target = vaelpack_plan::Target {
                os: os.into(),
                arch: arch.into(),
                abi: None,
            };
            let argv = vaelpack_plan::builder_argv_for_target(
                &builder,
                Path::new("out; literal.exe"),
                Some(&target),
            )
            .unwrap();
            assert_eq!(
                &argv[argv.len() - 3..],
                &["--target", expected, "source; literal.ts"]
            );
            assert!(argv.contains(&"out; literal.exe".to_owned()));
        }
        let dir = tempfile::tempdir().unwrap();
        for (target, extra, path) in [
            (
                "os='linux'\narch='x86_64'\nabi='musl'",
                "",
                "app-{os}-{arch}",
            ),
            (
                "os='linux'\narch='x86_64'",
                "\ntarget='override'",
                "app-{os}-{arch}",
            ),
            ("os='windows'\narch='x86_64'", "", "app-{os}-{arch}"),
        ] {
            fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\n{target}\n[[artifact]]\nid='app'\npath='{path}'\nmatrix=true\n[artifact.build]\ntool='{tool}'\nentry='missing.ts'{extra}"))).unwrap();
            for action in ["plan", "build"] {
                let output = run(dir.path(), &[action]);
                assert!(!output.status.success());
                assert!(!dir.path().join("dist").exists());
            }
        }
    }
}

#[test]
fn deno_matrix_reuses_prebuilt_without_builder() {
    {
        let tool = "deno";
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
        fs::write(dir.path().join("vpack.toml"), config(&format!("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='{tool}'\nentry='missing.ts'\n[[package]]\nformat='zip'\nartifacts=['app']"))).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", "")
            .arg("package")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read(dir.path().join("app-linux-x86_64")).unwrap(),
            b"prebuilt"
        );
        assert!(
            dir.path()
                .join("dist/hello-0.1.0-linux-x86_64.zip")
                .exists()
        );
    }
}

#[cfg(unix)]
#[test]
fn deno_windows_matrix_rejects_uppercase_extension_before_builder() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let deno = bin.join("deno");
    fs::write(&deno, "#!/bin/sh\nprintf invoked > marker\n").unwrap();
    fs::set_permissions(&deno, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}.EXE'\nmatrix=true\n[artifact.build]\ntool='deno'\nentry='app.ts'\n")).unwrap();
    for action in ["plan", "build"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(action)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "vpack: Deno Windows matrix output requires an .exe extension\n"
        );
        assert!(!dir.path().join("marker").exists());
    }
}

#[cfg(unix)]
#[test]
fn deno_matrix_cli_passes_literal_arguments_and_saves_output() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = dir.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let index = args.iter().position(|arg| arg == "--output").unwrap();
    std::fs::write(&args[index + 1], args.join("\n")).unwrap();
}"#,
    )
    .unwrap();
    let compiled = Command::new("rustc")
        .args(["--edition=2021", "-o"])
        .arg(bin.join("deno"))
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='aarch64'\n[[target]]\nos='windows'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch};touch marker.exe'\nmatrix=true\n[artifact.build]\ntool='deno'\nentry='source;touch marker'\n")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (os, arch, target) in [
        ("linux", "aarch64", "aarch64-unknown-linux-gnu"),
        ("windows", "x86_64", "x86_64-pc-windows-msvc"),
    ] {
        let output = fs::read_to_string(
            dir.path()
                .join(format!("out/app-{os}-{arch};touch marker.exe")),
        )
        .unwrap();
        let args: Vec<_> = output.lines().collect();
        assert_eq!(args.len(), 6);
        assert_eq!(&args[..2], &["compile", "--output"]);
        assert!(
            args[2].ends_with(&format!("app-{os}-{arch};touch marker.exe")),
            "unexpected builder output filename"
        );
        assert_eq!(&args[3..], &["--target", target, "source;touch marker"]);
    }
    assert!(!dir.path().join("marker").exists());
    assert!(!dir.path().join("marker.exe").exists());
}

#[cfg(unix)]
#[test]
#[ignore = "requires Linux x86-64 and VPACK_TEST_DENO_BINARY; run the explicit interoperability lane"]
fn deno_matrix_native_interoperability() {
    use std::os::unix::fs::symlink;
    assert!(
        std::env::consts::OS == "linux" && std::env::consts::ARCH == "x86_64",
        "Deno native interoperability requires Linux x86-64"
    );
    let deno = std::env::var_os("VPACK_TEST_DENO_BINARY")
        .expect("set VPACK_TEST_DENO_BINARY to an absolute path to the Deno executable");
    assert!(
        Path::new(&deno).is_absolute() && Path::new(&deno).is_file(),
        "VPACK_TEST_DENO_BINARY must be an absolute path to a Deno executable"
    );
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink(&deno, bin.join("deno")).unwrap();
    fs::write(
        dir.path().join("source.ts"),
        "console.log('deno fixture');\n",
    )
    .unwrap();
    // Do not let an ancestor's node_modules tree become part of the fixture.
    fs::write(dir.path().join("deno.json"), r#"{"nodeModulesDir":"none"}"#).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='deno'\nentry='source.ts'\n[[package]]\nformat='zip'\nartifacts=['app']")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .env("DENO_DIR", dir.path().join("deno-cache"))
        .arg("package")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let executable = dir.path().join("out/app-linux-x86_64");
    let bytes = fs::read(&executable).unwrap();
    assert_eq!(&bytes[..5], b"\x7fELF\x02");
    assert_eq!(&bytes[18..20], &[62, 0]);
    let output = Command::new(&executable).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"deno fixture\n");
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .is_file()
    );
}

#[cfg(unix)]
#[test]
fn deno_matrix_rejects_symlink_output_ancestor_before_builder() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    symlink("real", dir.path().join("alias")).unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='alias/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='deno'\nentry='missing.ts'")).unwrap();
    let output = run(dir.path(), &["build"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("symlink"));
    assert!(!dir.path().join("real/app-linux-x86_64").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_matrix_cli_literal_config_prebuilt_and_cross_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let source = dir.path().join("fake.rs");
    fs::write(
        &source,
        r#"fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 3);
    assert_eq!(args[1], "--build-sea");
    let config = std::fs::read_to_string(&args[2]).unwrap();
    let output = config.split("\"output\":\"").nth(1).unwrap().split('"').next().unwrap();
    std::fs::write(output, &config).unwrap();
}"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .args(["--edition=2021", "-o"])
            .arg(bin.join("node"))
            .arg(source)
            .status()
            .unwrap()
            .success()
    );
    let artifact = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='node'\nentry='source;touch marker'\n";
    fs::write(dir.path().join("vpack.toml"), config(artifact)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = dir.path().join("out/app-linux-x86_64");
    let contents = fs::read_to_string(&output).unwrap();
    assert!(contents.contains("\"main\":\"source;touch marker\""));
    assert!(contents.contains("\"useSnapshot\":false"));
    assert!(contents.contains("\"useCodeCache\":false"));
    assert!(!dir.path().join("marker").exists());
    fs::write(&output, b"prebuilt").unwrap();
    fs::remove_file(bin.join("node")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(fs::read(&output).unwrap(), b"prebuilt");
    fs::write(
        dir.path().join("vpack.toml"),
        config(&artifact.replace("arch='x86_64'", "arch='aarch64'")),
    )
    .unwrap();
    let result = run(dir.path(), &["build"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Node SEA requires the host target"));
    assert!(!dir.path().join("out/app-linux-aarch64").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_preparation_exposes_usable_literal_json_and_argv() {
    let builder: vaelpack_plan::Builder =
        serde_json::from_value(serde_json::json!({"tool":"node", "entry":"source\"\\entry.cjs"}))
            .unwrap();
    let output = Path::new("out\"\\app");
    let config = Path::new("config\"\\file.json");
    assert!(vaelpack_plan::builder_argv(&builder, output).is_err());
    let prepared = vaelpack_plan::prepare_node_sea(&builder, output, config, None).unwrap();
    assert_eq!(
        prepared.argv,
        ["node", "--build-sea", "config\"\\file.json"]
    );
    let json: serde_json::Value = serde_json::from_str(&prepared.config_json).unwrap();
    assert_eq!(json["main"], "source\"\\entry.cjs");
    assert_eq!(json["output"], "out\"\\app");
    assert_eq!(json["useSnapshot"], false);
    assert_eq!(json["useCodeCache"], false);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_preparation_rejects_source_and_destination_aliases_without_writes() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.cjs");
    let output = dir.path().join("output");
    let config = dir.path().join("config.json");
    fs::write(&source, b"original source").unwrap();
    let builder: vaelpack_plan::Builder = serde_json::from_value(
        serde_json::json!({"tool":"node", "entry":source.to_str().unwrap()}),
    )
    .unwrap();
    let source_link = dir.path().join("source-link");
    let source_hard = dir.path().join("source-hard");
    symlink(&source, &source_link).unwrap();
    fs::hard_link(&source, &source_hard).unwrap();
    for (out, cfg) in [
        (&source, &config),
        (&output, &source),
        (&output, &output),
        (&source_link, &config),
        (&output, &source_link),
        (&source_hard, &config),
        (&output, &source_hard),
    ] {
        assert!(vaelpack_plan::prepare_node_sea(&builder, out, cfg, None).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"original source");
    }
    fs::write(&output, b"existing output").unwrap();
    let output_link = dir.path().join("output-link");
    let output_hard = dir.path().join("output-hard");
    symlink(&output, &output_link).unwrap();
    fs::hard_link(&output, &output_hard).unwrap();
    for cfg in [&output_link, &output_hard] {
        assert!(vaelpack_plan::prepare_node_sea(&builder, &output, cfg, None).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"existing output");
        assert_eq!(fs::read(&source).unwrap(), b"original source");
    }
    let prepared = vaelpack_plan::prepare_node_sea(&builder, &output, &config, None).unwrap();
    let json: serde_json::Value = serde_json::from_str(&prepared.config_json).unwrap();
    assert_eq!(json["main"], source.to_str().unwrap());
    assert_eq!(json["output"], output.to_str().unwrap());
    assert!(!config.exists());
    assert_eq!(fs::read(source).unwrap(), b"original source");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_build_refuses_entry_aliases_before_any_builder() {
    use std::os::unix::fs::symlink;
    for case in [
        "same",
        "symlink",
        "hardlink",
        "missing",
        "package",
        "other-artifact",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.cjs");
        let (entry, output, rebuild, extra) = match case {
            "same" => ("source.cjs", "source.cjs", true, ""),
            "symlink" => {
                fs::create_dir(dir.path().join("real")).unwrap();
                symlink("real", dir.path().join("alias")).unwrap();
                fs::write(dir.path().join("real/source.cjs"), b"source bytes").unwrap();
                ("alias/source.cjs", "real/source.cjs", true, "")
            }
            "hardlink" => {
                fs::write(&source, b"source bytes").unwrap();
                fs::hard_link(&source, dir.path().join("linked")).unwrap();
                ("source.cjs", "linked", true, "")
            }
            "missing" => ("missing.cjs", "missing.cjs", false, ""),
            "package" => {
                fs::create_dir(dir.path().join("dist")).unwrap();
                fs::write(dir.path().join("dist/hello-0.1.0.zip"), b"source bytes").unwrap();
                (
                    "dist/hello-0.1.0.zip",
                    "result",
                    false,
                    "[[package]]\nformat='zip'\nartifacts=['node']\n",
                )
            }
            "other-artifact" => (
                "source.cjs",
                "result",
                false,
                "[[artifact]]\nid='other'\npath='source.cjs'\nrebuild=true\n[artifact.build]\ntool='command'\nargv='sh marker.sh {out}'\n",
            ),
            _ => unreachable!(),
        };
        if matches!(case, "same" | "other-artifact") {
            fs::write(&source, b"source bytes").unwrap();
        }
        fs::write(
            dir.path().join("marker.sh"),
            ": > marker\nprintf result > \"$1\"\n",
        )
        .unwrap();
        let body = format!(
            "[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='sh marker.sh {{out}}'\n[[artifact]]\nid='node'\npath='{output}'\nrebuild={rebuild}\n[artifact.build]\ntool='node'\nentry='{entry}'\n{extra}"
        );
        fs::write(dir.path().join("vpack.toml"), config(&body)).unwrap();
        let result = run(dir.path(), &["build"]);
        assert!(!result.status.success(), "accepted {case}");
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        if case == "hardlink" {
            // Existing writable outputs with multiple links are rejected by the
            // earlier general output guard, before the Node-specific comparison.
            assert!(diagnostic.contains("multiple hard links"), "{diagnostic}");
        } else {
            assert!(
                diagnostic.contains("Node entry aliases a writable output destination"),
                "{case}: {diagnostic}"
            );
        }
        assert!(
            !dir.path().join("marker").exists(),
            "builder ran for {case}"
        );
        assert!(!dir.path().join("earlier").exists());
        if case == "missing" {
            assert!(!dir.path().join(entry).exists());
        } else {
            assert_eq!(
                fs::read(dir.path().join(entry)).unwrap(),
                b"source bytes",
                "{case}"
            );
        }
    }
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("source.cjs"), b"prebuilt").unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='app'\npath='source.cjs'\n[artifact.build]\ntool='node'\nentry='source.cjs'\n")).unwrap();
    success(dir.path(), &["build"]);
    assert_eq!(
        fs::read(dir.path().join("source.cjs")).unwrap(),
        b"prebuilt"
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_entry_checksum_and_installer_copy_collisions_refuse_before_build() {
    for (entry, extra) in [
        ("dist/SHA256SUMS", "[checksum]\nalgorithms=['sha256']\n"),
        (
            "dist/earlier",
            "[[package]]\nformat='install.sh'\nartifacts=['earlier']\n",
        ),
        (
            "dist/hello-0.1.0.tgz",
            "[[artifact]]\nid='npm-app'\npath='npm-app'\nnpm_os='linux'\nnpm_cpu='x64'\n[artifact.build]\ntool='command'\nargv='touch npm-app'\n[[package]]\nformat='npm'\nartifacts=['npm-app']\n[package.npm]\nos='linux'\ncpu='x64'\nbin='hello'\n",
        ),
        (
            "dist/hello.json",
            concat!(
                "[[package]]\nformat='scoop'\nartifacts=[]\n[package.scoop]\n",
                "url='https://TEST_HOST/app.zip'\nsha256='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'\n",
                "architecture='64bit'\nbin='app.exe'\ndescription='tool'\n",
                "homepage='https://TEST_HOST/'\nlicense='MIT'\n"
            ),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("dist")).unwrap();
        fs::write(dir.path().join(entry), b"protected source").unwrap();
        fs::write(dir.path().join("marker.sh"), ": > marker\n").unwrap();
        let extra = extra.replace("TEST_HOST", &["example", "org"].join("."));
        let body = format!(
            "{extra}[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='sh marker.sh {{out}}'\n[[artifact]]\nid='node'\npath='node-output'\n[artifact.build]\ntool='node'\nentry='{entry}'\n"
        );
        fs::write(dir.path().join("vpack.toml"), config(&body)).unwrap();
        let result = run(dir.path(), &["package"]);
        assert!(!result.status.success(), "{entry}");
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(
            diagnostic.contains("Node entry aliases a writable output destination"),
            "{entry}: {diagnostic}"
        );
        assert!(!dir.path().join("marker").exists(), "{entry}");
        assert!(!dir.path().join("earlier").exists(), "{entry}");
        assert_eq!(
            fs::read(dir.path().join(entry)).unwrap(),
            b"protected source"
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn node_cross_target_prebuilt_plans_builds_and_packages_but_rebuild_refuses() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("node");
    fs::write(&fake, "#!/bin/sh\n: > marker\nexit 1\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("app-linux-aarch64"), b"prebuilt").unwrap();
    let artifact = "[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='node'\nentry='missing.cjs'\n[[package]]\nformat='zip'\nartifacts=['app']\n";
    fs::write(dir.path().join("vpack.toml"), config(artifact)).unwrap();
    for command in ["plan", "build", "package"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(command)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-aarch64.zip")
            .is_file()
    );
    assert_eq!(
        fs::read(dir.path().join("app-linux-aarch64")).unwrap(),
        b"prebuilt"
    );
    assert!(!dir.path().join("marker").exists());
    fs::write(
        dir.path().join("vpack.toml"),
        config(&artifact.replace("matrix=true", "matrix=true\nrebuild=true")),
    )
    .unwrap();
    for command in ["build", "package"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg(command)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Node SEA requires the host target")
        );
    }
    assert_eq!(
        fs::read(dir.path().join("app-linux-aarch64")).unwrap(),
        b"prebuilt"
    );
    assert!(!dir.path().join("marker").exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires VPACK_TEST_NODE_BINARY; run the explicit interoperability lane"]
fn node_matrix_native_interoperability() {
    use std::os::unix::fs::symlink;
    let node = std::env::var_os("VPACK_TEST_NODE_BINARY")
        .expect("set VPACK_TEST_NODE_BINARY to an absolute path to Node");
    assert!(
        Path::new(&node).is_absolute() && Path::new(&node).is_file(),
        "VPACK_TEST_NODE_BINARY must name an executable Node binary"
    );
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink(&node, bin.join("node")).unwrap();
    fs::write(
        dir.path().join("source.cjs"),
        "console.log('node fixture');\n",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{os}-{arch}'\nmatrix=true\n[artifact.build]\ntool='node'\nentry='source.cjs'\n[[package]]\nformat='zip'\nartifacts=['app']")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("package")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let executable = dir.path().join("out/app-linux-x86_64");
    let bytes = fs::read(&executable).unwrap();
    assert_eq!(&bytes[..5], b"\x7fELF\x02");
    assert_eq!(&bytes[18..20], &[62, 0]);
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"node fixture\n");
    assert!(
        dir.path()
            .join("dist/hello-0.1.0-linux-x86_64.zip")
            .is_file()
    );
    fs::write(
        dir.path().join("source\"\\fixture.cjs"),
        "console.log('quoted fixture');\n",
    )
    .unwrap();
    fs::write(dir.path().join("vpack.toml"), config("[[artifact]]\nid='app'\npath='out/node-sea-config'\n[artifact.build]\ntool='node'\nentry='source\"\\fixture.cjs'\n")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(dir.path())
        .env("PATH", &bin)
        .arg("build")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = Command::new(dir.path().join("out/node-sea-config"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"quoted fixture\n");
    let builder: vaelpack_plan::Builder = serde_json::from_value(
        serde_json::json!({"tool": "node", "entry": "source\"\\fixture.cjs"}),
    )
    .unwrap();
    let prepared = vaelpack_plan::prepare_node_sea(
        &builder,
        Path::new("out/quoted\"\\output"),
        Path::new("config\"\\quoted.json"),
        None,
    )
    .unwrap();
    fs::write(dir.path().join(&prepared.argv[2]), prepared.config_json).unwrap();
    let result = Command::new(&node)
        .current_dir(dir.path())
        .args(&prepared.argv[1..])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = Command::new(dir.path().join("out/quoted\"\\output"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"quoted fixture\n");
}

#[cfg(unix)]
#[test]
fn deb_matrix_builds_and_validates_before_effects() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("go"),
        "#!/bin/sh\nprintf invoked >> marker\nprintf '%s/%s' \"$GOOS\" \"$GOARCH\" > \"$3\"\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("go"), fs::Permissions::from_mode(0o755)).unwrap();
    let input = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\ndeb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\n[artifact.build]\ntool='go'\npackage='.'\n[[artifact]]\nid='shared'\npath='shared'\ndeb_architecture='all'\ndeb_target_neutral=true\n[[package]]\nformat='deb'\nartifacts=['app','shared']\n[package.deb]\narchitectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer='Example'\ndescription='Example'";
    fs::write(dir.path().join("shared"), b"neutral").unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
    let invoke = |text: &str| {
        fs::write(dir.path().join("vpack.toml"), config(text)).unwrap();
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("package")
            .output()
            .unwrap()
    };
    let result = invoke(input);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(dir.path().join("marker")).unwrap(), b"invoked");
    assert_deb_matrix_contents(dir.path());
    let original = fs::read(dir.path().join("dist/hello-0.1.0-linux-x86_64.deb")).unwrap();
    fs::remove_file(dir.path().join("app-linux-aarch64")).unwrap();
    for invalid in [
        input.replacen("'linux-aarch64'='arm64'", "'linux-aarch64'='amd64'", 1),
        input.replace(
            "architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer",
            "architectures={'linux-x86_64'='amd64'}\nmaintainer",
        ),
        input.replace(
            "architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer",
            "architectures={'linux-x86_64'='amd64','linux-aarch64'='amd64'}\nmaintainer",
        ),
        input.replace("deb_target_neutral=true", "deb_target_neutral=false"),
        input.replace("arch='aarch64'", "arch='aarch64'\nabi='gnu'"),
        input.replace("os='linux'\narch='aarch64'", "os='windows'\narch='aarch64'"),
        input.replace("path='shared'", "path='dist/hello-0.1.0-linux-x86_64.deb'"),
    ] {
        fs::remove_file(dir.path().join("marker")).unwrap();
        let result = invoke(&invalid);
        assert!(!result.status.success());
        assert!(!dir.path().join("marker").exists());
        assert_eq!(
            fs::read(dir.path().join("dist/hello-0.1.0-linux-x86_64.deb")).unwrap(),
            original
        );
        fs::write(dir.path().join("marker"), b"invoked").unwrap();
    }
}

#[cfg(unix)]
fn assert_deb_matrix_contents(dir: &Path) {
    for (arch, deb_arch, expected) in [
        ("x86_64", "amd64", &b"prebuilt"[..]),
        ("aarch64", "arm64", &b"linux/arm64"[..]),
    ] {
        let bytes = fs::read(dir.join(format!("dist/hello-0.1.0-linux-{arch}.deb"))).unwrap();
        assert_eq!(&bytes[..8], b"!<arch>\n");
        let mut offset = 8;
        let mut members = std::collections::HashMap::new();
        while offset < bytes.len() {
            let header = &bytes[offset..offset + 60];
            assert_eq!(&header[58..], b"`\n");
            let name = std::str::from_utf8(&header[..16])
                .unwrap()
                .trim()
                .to_owned();
            let size: usize = std::str::from_utf8(&header[48..58])
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            offset += 60;
            members.insert(name, bytes[offset..offset + size].to_vec());
            offset += size + size % 2;
        }
        assert_eq!(members["debian-binary"], b"2.0\n");
        let mut control = tar::Archive::new(flate2::read::GzDecoder::new(
            members["control.tar.gz"].as_slice(),
        ));
        let mut text = String::new();
        control
            .entries()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains(&format!("Architecture: {deb_arch}\n")));
        let mut data = tar::Archive::new(flate2::read::GzDecoder::new(
            members["data.tar.gz"].as_slice(),
        ));
        let mut contents = std::collections::HashMap::new();
        for entry in data.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            contents.insert(path, bytes);
        }
        assert_eq!(
            contents[Path::new(&format!("usr/bin/app-linux-{arch}"))],
            expected
        );
        assert_eq!(contents[Path::new("usr/bin/shared")], b"neutral");
    }
}

#[cfg(unix)]
#[test]
fn deb_matrix_assertion_diagnostics_are_specific_and_preflighted() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("go"), "#!/bin/sh\nprintf invoked > marker\n").unwrap();
    fs::set_permissions(bin.join("go"), fs::Permissions::from_mode(0o755)).unwrap();
    let input = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\ndeb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\n[artifact.build]\ntool='go'\npackage='.'\n[[artifact]]\nid='shared'\npath='shared'\ndeb_architecture='all'\ndeb_target_neutral=true\n[[package]]\nformat='deb'\nartifacts=['app','shared']\n[package.deb]\narchitectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer='Example'\ndescription='Example'";
    let artifact_map = "deb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}";
    let package_map = "architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer";
    let cases = [
        (input.replace(artifact_map, "deb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64','linux-aarch6'='secret-value'}"), "artifact app assertion has unknown target key linux-aarch6"),
        (input.replace(package_map, "architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64','linux-aarch6'='secret-value'}\nmaintainer"), "package assertion has unknown target key linux-aarch6"),
        (input.replace(artifact_map, "deb_architectures={'linux-x86_64'='amd64'}"), "artifact app architecture assertion missing for target linux-aarch64; expected arm64"),
        (input.replace(artifact_map, "deb_architectures={'linux-x86_64'='amd64','linux-aarch64'='secret-value'}"), "artifact app architecture assertion mismatched for target linux-aarch64; expected arm64"),
        (input.replace(package_map, "architectures={'linux-x86_64'='amd64'}\nmaintainer"), "package architecture assertion missing for target linux-aarch64; expected arm64"),
        (input.replace(package_map, "architectures={'linux-x86_64'='secret-value','linux-aarch64'='arm64'}\nmaintainer"), "package architecture assertion mismatched for target linux-x86_64; expected amd64"),
        (input.replace("deb_target_neutral=true", "deb_target_neutral=false"), "shared artifact shared requires deb_target_neutral=true and deb_architecture=all"),
    ];
    for (invalid, expected) in cases {
        fs::write(dir.path().join("vpack.toml"), config(&invalid)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("package")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("secret-value"));
        assert!(!dir.path().join("marker").exists());
        assert!(!dir.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn deb_and_rpm_matrix_share_target_specific_artifacts() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("go"),
        "#!/bin/sh\nprintf invoked >> marker\nprintf '%s/%s' \"$GOOS\" \"$GOARCH\" > \"$3\"\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("go"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("shared"), b"neutral").unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
    let input = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\ndeb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nrpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\n[artifact.build]\ntool='go'\npackage='.'\n[[artifact]]\nid='shared'\npath='shared'\ndeb_architecture='all'\ndeb_target_neutral=true\nrpm_architecture='noarch'\nrpm_target_neutral=true\n[[package]]\nformat='deb'\nartifacts=['app','shared']\n[package.deb]\narchitectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}\nmaintainer='Example'\ndescription='Example'\n[[package]]\nformat='rpm'\nartifacts=['app','shared']\n[package.rpm]\narchitectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\nrelease='1'\nlicense='MIT'\nsummary='Example'";
    let invoke = |text: &str| {
        fs::write(dir.path().join("vpack.toml"), config(text)).unwrap();
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("package")
            .output()
            .unwrap()
    };
    let output = invoke(input);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.path().join("marker")).unwrap(), b"invoked");
    assert_deb_matrix_contents(dir.path());
    for (arch, expected) in [
        ("x86_64", &b"prebuilt"[..]),
        ("aarch64", &b"linux/arm64"[..]),
    ] {
        let pkg = rpm::Package::open(
            dir.path()
                .join(format!("dist/hello-0.1.0-linux-{arch}.rpm")),
        )
        .unwrap();
        assert_eq!(pkg.metadata.get_arch().unwrap(), arch);
        let files: std::collections::HashMap<_, _> = pkg
            .files()
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                (
                    file.metadata.path().clone(),
                    file.content().unwrap().to_vec(),
                )
            })
            .collect();
        assert_eq!(files.len(), 2);
        assert_eq!(
            files[Path::new(&format!("/usr/bin/app-linux-{arch}"))],
            expected
        );
        assert_eq!(files[Path::new("/usr/bin/shared")], b"neutral");
    }
    fs::remove_file(dir.path().join("marker")).unwrap();
    fs::remove_file(dir.path().join("app-linux-aarch64")).unwrap();
    for invalid in [
        input.replace(
            "deb_architectures={'linux-x86_64'='amd64','linux-aarch64'='arm64'}",
            "deb_architectures={'linux-x86_64'='amd64','linux-aarch64'='amd64'}",
        ),
        input.replace(
            "rpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}",
            "rpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='x86_64'}",
        ),
    ] {
        let output = invoke(&invalid);
        assert!(!output.status.success());
        assert!(!dir.path().join("marker").exists());
    }
}

#[cfg(unix)]
#[test]
fn rpm_matrix_packages_are_target_specific_and_preflighted() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("go"),
        "#!/bin/sh\nprintf invoked >> marker\nprintf '%s/%s' \"$GOOS\" \"$GOARCH\" > \"$3\"\n",
    )
    .unwrap();
    fs::set_permissions(bin.join("go"), fs::Permissions::from_mode(0o755)).unwrap();
    let input = "[[target]]\nos='linux'\narch='x86_64'\n[[target]]\nos='linux'\narch='aarch64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\nrpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\n[artifact.build]\ntool='go'\npackage='.'\n[[artifact]]\nid='shared'\npath='shared'\nrpm_architecture='noarch'\nrpm_target_neutral=true\n[[package]]\nformat='rpm'\nartifacts=['app','shared']\n[package.rpm]\narchitectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\nrelease='1'\nlicense='MIT'\nsummary='Example'\nrequires=['glibc >= 2:2.34-1','libc.so.6()(64bit)']";
    fs::write(dir.path().join("shared"), b"neutral").unwrap();
    fs::write(dir.path().join("app-linux-x86_64"), b"prebuilt").unwrap();
    let invoke = |text: &str| {
        fs::write(dir.path().join("vpack.toml"), config(text)).unwrap();
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("package")
            .output()
            .unwrap()
    };
    let output = invoke(input);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(dir.path().join("marker")).unwrap(), b"invoked");
    for (arch, expected) in [
        ("x86_64", &b"prebuilt"[..]),
        ("aarch64", &b"linux/arm64"[..]),
    ] {
        let pkg = rpm::Package::open(
            dir.path()
                .join(format!("dist/hello-0.1.0-linux-{arch}.rpm")),
        )
        .unwrap();
        assert_eq!(pkg.metadata.get_arch().unwrap(), arch);
        assert_eq!(pkg.metadata.get_name().unwrap(), "hello");
        assert_eq!(pkg.metadata.get_release().unwrap(), "1");
        let requires = pkg.metadata.get_requires().unwrap();
        assert!(requires.contains(&rpm::Dependency::greater_eq("glibc", "2:2.34-1")));
        assert!(requires.contains(&rpm::Dependency::any("libc.so.6()(64bit)")));
        let files: std::collections::HashMap<_, _> = pkg
            .files()
            .unwrap()
            .map(|f| {
                let f = f.unwrap();
                (f.metadata.path().clone(), f.content().unwrap().to_vec())
            })
            .collect();
        assert_eq!(files.len(), 2);
        assert_eq!(
            files[Path::new(&format!("/usr/bin/app-linux-{arch}"))],
            expected
        );
        assert_eq!(files[Path::new("/usr/bin/shared")], b"neutral");
    }
    let original = fs::read(dir.path().join("dist/hello-0.1.0-linux-x86_64.rpm")).unwrap();
    fs::remove_file(dir.path().join("app-linux-aarch64")).unwrap();
    let artifact_map = "rpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}";
    let package_map = "architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64'}\nrelease";
    for invalid in [
        input.replace(artifact_map, "rpm_architectures={'linux-x86_64'='x86_64'}"),
        input.replace(artifact_map, "rpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='x86_64'}"),
        input.replace(artifact_map, "rpm_architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64','unknown'='x'}"),
        input.replace(package_map, "architectures={'linux-x86_64'='x86_64'}\nrelease"),
        input.replace(package_map, "architectures={'linux-x86_64'='x86_64','linux-aarch64'='x86_64'}\nrelease"),
        input.replace(package_map, "architectures={'linux-x86_64'='x86_64','linux-aarch64'='aarch64','unknown'='x'}\nrelease"),
        input.replace("rpm_target_neutral=true", "rpm_target_neutral=false"),
        input.replace("arch='aarch64'", "arch='aarch64'\nabi='gnu'"),
        input.replace("os='linux'\narch='aarch64'", "os='windows'\narch='aarch64'"),
        input.replace("arch='aarch64'", "arch='riscv64'"),
        input.replace("path='shared'", "path='dist/hello-0.1.0-linux-x86_64.rpm'"),
    ] {
        fs::remove_file(dir.path().join("marker")).unwrap();
        let output = invoke(&invalid);
        assert!(!output.status.success());
        assert!(!dir.path().join("marker").exists());
        assert_eq!(fs::read(dir.path().join("dist/hello-0.1.0-linux-x86_64.rpm")).unwrap(), original);
        fs::write(dir.path().join("marker"), b"invoked").unwrap();
    }
}

#[cfg(unix)]
#[test]
fn rpm_matrix_rejects_symlinked_output_ancestor_and_alias_before_builder() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for variant in ["ancestor", "output"] {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("go"), "#!/bin/sh\nprintf invoked > marker\n").unwrap();
        fs::set_permissions(bin.join("go"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.path().join("source"), b"protected source").unwrap();
        let output = "hello-0.1.0-linux-x86_64.rpm";
        if variant == "ancestor" {
            fs::create_dir(dir.path().join("real")).unwrap();
            symlink("real", dir.path().join("dist")).unwrap();
            fs::hard_link(
                dir.path().join("source"),
                dir.path().join("real").join(output),
            )
            .unwrap();
        } else {
            fs::create_dir(dir.path().join("dist")).unwrap();
            symlink("../source", dir.path().join("dist").join(output)).unwrap();
        }
        let input = "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='app-{os}-{arch}'\nmatrix=true\nrpm_architectures={'linux-x86_64'='x86_64'}\n[artifact.build]\ntool='go'\npackage='.'\n[[package]]\nformat='rpm'\nartifacts=['app']\n[package.rpm]\narchitectures={'linux-x86_64'='x86_64'}\nrelease='1'\nlicense='MIT'\nsummary='Example'";
        fs::write(dir.path().join("vpack.toml"), config(input)).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", &bin)
            .arg("package")
            .output()
            .unwrap();
        assert!(!result.status.success(), "{variant}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("symlink"),
            "{variant}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!dir.path().join("marker").exists(), "{variant}");
        assert!(!dir.path().join("app-linux-x86_64").exists(), "{variant}");
        assert_eq!(
            fs::read(dir.path().join("source")).unwrap(),
            b"protected source",
            "{variant}"
        );
        assert_eq!(
            fs::symlink_metadata(dir.path().join("dist").join(output))
                .unwrap()
                .file_type()
                .is_symlink(),
            variant == "output"
        );
    }
}

#[cfg(unix)]
#[test]
fn pacman_rejects_tampered_archives_without_replacing_destination() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("hello"), b"payload").unwrap();
    let extra = "[[artifact]]\nid='app'\npath='hello'\npacman_architecture='x86_64'\n[[package]]\nformat='pacman'\nartifacts=['app']\n[package.pacman]\narchitecture='x86_64'\ndescription='Example'";
    fs::write(dir.path().join("vpack.toml"), config(extra)).unwrap();
    fs::create_dir(dir.path().join("dist")).unwrap();
    let destination = dir.path().join("dist/hello-0.1.0-1-x86_64.pkg.tar.gz");
    let fixture = dir.path().join("fixture.gz");
    let shell = Command::new("sh")
        .args(["-c", "command -v sh"])
        .output()
        .unwrap();
    let shell = std::str::from_utf8(&shell.stdout).unwrap().trim();
    let cp = Command::new("sh")
        .args(["-c", "command -v cp"])
        .output()
        .unwrap();
    let cp = std::str::from_utf8(&cp.stdout).unwrap().trim();
    let fake = dir.path().join("makepkg");
    fs::write(&fake, format!("#!{shell}\nif [ \"$1\" = --version ]; then exit 0; fi\n{cp} '{}' \"$PKGDEST/hello-0.1.0-1-x86_64.pkg.tar.gz\"\n", fixture.display())).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    for case in [
        "valid",
        "extra",
        "install",
        "traversal",
        "dot-path",
        "duplicate",
        "symlink",
        "dir-symlink",
        "metadata-symlink",
        "usr-mode-000",
        "usr-mode-777",
        "bin-mode-000",
        "bin-mode-777",
        "usr-mode-special",
        "bin-mode-special",
    ] {
        make_tampered_pacman_fixture(&fixture, case);
        fs::write(&destination, b"previous destination").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(dir.path())
            .env("PATH", dir.path())
            .arg("package")
            .output()
            .unwrap();
        if case == "valid" {
            assert!(
                output.status.success(),
                "valid fixture rejected: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            continue;
        }
        assert!(!output.status.success(), "accepted {case}");
        assert_eq!(
            fs::read(&destination).unwrap(),
            b"previous destination",
            "{case}"
        );
    }
}

#[cfg(unix)]
fn make_tampered_pacman_fixture(fixture: &Path, case: &str) {
    use std::io::Write as _;
    let gz = flate2::write::GzEncoder::new(
        fs::File::create(fixture).unwrap(),
        flate2::Compression::default(),
    );
    let mut archive = tar::Builder::new(gz);
    let mut add = |name: &str, data: &[u8], kind: tar::EntryType, mode: u32| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(data.len() as u64);
        header.set_mode(mode);
        if name.contains("..") {
            let bytes = name.as_bytes();
            header.as_mut_bytes()[..bytes.len()].copy_from_slice(bytes);
        } else {
            header.set_path(name).unwrap();
        }
        if kind.is_symlink() {
            header.set_link_name("target").unwrap();
        }
        header.set_cksum();
        archive.append(&header, data).unwrap();
    };
    add(
        ".PKGINFO",
        b"pkgname = hello\npkgver = 0.1.0-1\narch = x86_64\n",
        tar::EntryType::Regular,
        0o644,
    );
    add(
        ".BUILDINFO",
        b"",
        if case == "metadata-symlink" {
            tar::EntryType::Symlink
        } else {
            tar::EntryType::Regular
        },
        0o644,
    );
    add(".MTREE", b"", tar::EntryType::Regular, 0o644);
    add(
        "usr/",
        b"",
        if case == "dir-symlink" {
            tar::EntryType::Symlink
        } else {
            tar::EntryType::Directory
        },
        match case {
            "usr-mode-000" => 0,
            "usr-mode-777" => 0o777,
            "usr-mode-special" => 0o4755,
            _ => 0o755,
        },
    );
    add(
        "usr/bin/",
        b"",
        tar::EntryType::Directory,
        match case {
            "bin-mode-000" => 0,
            "bin-mode-777" => 0o777,
            "bin-mode-special" => 0o1755,
            _ => 0o755,
        },
    );
    add(
        "usr/bin/hello",
        if case == "symlink" { b"" } else { b"payload" },
        if case == "symlink" {
            tar::EntryType::Symlink
        } else {
            tar::EntryType::Regular
        },
        0o755,
    );
    match case {
        "extra" => add("usr/bin/evil", b"extra", tar::EntryType::Regular, 0o755),
        "install" => add(".INSTALL", b"script", tar::EntryType::Regular, 0o644),
        "dot-path" => add("usr/./bin/evil", b"extra", tar::EntryType::Regular, 0o755),
        "traversal" => add("usr/bin/../evil", b"extra", tar::EntryType::Regular, 0o755),
        "duplicate" => add("usr/bin/hello", b"payload", tar::EntryType::Regular, 0o755),
        _ => {}
    }
    drop(add);
    archive
        .into_inner()
        .unwrap()
        .finish()
        .unwrap()
        .flush()
        .unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_builder_literal_arguments_aliases_and_prebuilt() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake-uv");
    fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$@\" > argv-log\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --distpath ]; then shift; mkdir -p \"$1\"; printf built > \"$1/vpack-uv-artifact\"; fi; shift; done\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let entry = "source;touch marker.py";
    fs::create_dir(dir.path().join("project")).unwrap();
    fs::write(dir.path().join("project").join(entry), "print('ok')").unwrap();
    let body = format!(
        "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='uv'\nentry='{entry}'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        dir.path().join("python").display()
    );
    fs::write(dir.path().join("vpack.toml"), config(&body)).unwrap();
    success(dir.path(), &["build"]);
    assert_eq!(
        fs::read(dir.path().join("out/app-linux-x86_64")).unwrap(),
        b"built"
    );
    let args = fs::read_to_string(dir.path().join("project/argv-log")).unwrap();
    for arg in [
        "--offline",
        "--no-python-downloads",
        "--no-project",
        "--no-sync",
        "--onefile",
        entry,
    ] {
        assert!(args.contains(arg));
    }
    assert!(!dir.path().join("marker.py").exists());
    fs::remove_file(dir.path().join("project/argv-log")).unwrap();
    let cross = body.replace("arch='x86_64'", "arch='aarch64'");
    fs::write(dir.path().join("vpack.toml"), config(&cross)).unwrap();
    assert!(!run(dir.path(), &["build"]).status.success());
    assert!(!dir.path().join("project/argv-log").exists());
    fs::create_dir_all(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("out/app-linux-aarch64"), b"prebuilt").unwrap();
    success(dir.path(), &["build"]);
    assert!(!dir.path().join("project/argv-log").exists());
    let alias = body
        .replace("out/app-{os}-{arch}", &format!("project/{entry}"))
        .replace("matrix=true", "matrix=false\nrebuild=true")
        .replace("[[target]]\nos='linux'\narch='x86_64'\n", "");
    fs::write(dir.path().join("vpack.toml"), config(&alias)).unwrap();
    let result = run(dir.path(), &["build"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("inside an active uv project"));
    assert_eq!(
        fs::read_to_string(dir.path().join("project").join(entry)).unwrap(),
        "print('ok')"
    );
    fs::hard_link(
        dir.path().join("project").join(entry),
        dir.path().join("source-link"),
    )
    .unwrap();
    fs::write(
        dir.path().join("vpack.toml"),
        config(&alias.replace(&format!("path='project/{entry}'"), "path='source-link'")),
    )
    .unwrap();
    assert!(!run(dir.path(), &["build"]).status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join("project").join(entry)).unwrap(),
        "print('ok')"
    );
    fs::write(&fake, "#!/bin/sh\necho PRIVATE_PAYLOAD >&2\nexit 1\n").unwrap();
    fs::write(dir.path().join("vpack.toml"), config(&body)).unwrap();
    fs::remove_file(dir.path().join("out/app-linux-x86_64")).unwrap();
    let failed = run(dir.path(), &["build"]);
    assert!(!failed.status.success());
    assert!(!String::from_utf8_lossy(&failed.stderr).contains("PRIVATE_PAYLOAD"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires VPACK_TEST_UV_BINARY and VPACK_TEST_UV_PYTHON; run explicit interoperability lane"]
fn uv_matrix_native_interoperability() {
    let uv = std::env::var("VPACK_TEST_UV_BINARY")
        .expect("set VPACK_TEST_UV_BINARY to an absolute uv executable");
    let python = std::env::var("VPACK_TEST_UV_PYTHON").expect(
        "set VPACK_TEST_UV_PYTHON to an absolute prepared Python interpreter with PyInstaller",
    );
    for value in [&uv, &python] {
        assert!(
            Path::new(value).is_absolute() && Path::new(value).is_file(),
            "native uv prerequisites must be absolute files"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("project")).unwrap();
    fs::write(
        dir.path().join("project/main.py"),
        "from helper import message\nprint(message())\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("project/helper.py"),
        "def message():\n    return 'uv native fixture'\n",
    )
    .unwrap();
    let body = format!(
        "[[target]]\nos='linux'\narch='x86_64'\n[[artifact]]\nid='app'\npath='out/app-{{os}}-{{arch}}'\nmatrix=true\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable={uv:?}\npython={python:?}\nproject='project'\n"
    );
    fs::write(dir.path().join("vpack.toml"), config(&body)).unwrap();
    success(dir.path(), &["build"]);
    let image = fs::read(dir.path().join("out/app-linux-x86_64")).unwrap();
    assert_eq!(&image[..6], b"\x7fELF\x02\x01");
    assert_eq!(&image[18..20], &[62, 0]);
    assert_eq!(fs::read_dir(dir.path().join("project")).unwrap().count(), 2);
    fs::rename(
        dir.path().join("project"),
        dir.path().join("project-hidden"),
    )
    .unwrap();
    let output = Command::new(dir.path().join("out/app-linux-x86_64"))
        .current_dir(dir.path())
        .env_clear()
        .env("PATH", dir.path().join("empty-path"))
        .env("TMPDIR", dir.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"uv native fixture\n");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_rejects_temporary_root_inside_project_before_any_builder() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::create_dir(root.join("project/tmp")).unwrap();
    fs::create_dir(root.join("safe-tmp")).unwrap();
    fs::write(root.join("project/main.py"), "print('ok')").unwrap();
    symlink(root.join("project/tmp"), root.join("tmp-alias")).unwrap();
    let fake = root.join("fake-uv");
    fs::write(&fake, "#!/bin/sh\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --distpath ]; then shift; mkdir -p \"$1\"; printf built > \"$1/vpack-uv-artifact\"; fi; shift; done\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let earlier = "[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
    let uv = format!(
        "[[artifact]]\nid='app'\npath='out/app'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&format!("{earlier}{uv}"))).unwrap();
    for temp in ["project/tmp", "tmp-alias"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(root)
            .env("TMPDIR", root.join(temp))
            .arg("build")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("temporary directory is inside an active uv project")
        );
        assert!(!root.join("marker").exists());
        assert!(!root.join("earlier").exists());
        assert!(!root.join("out").exists());
        assert_eq!(fs::read_dir(root.join("project/tmp")).unwrap().count(), 0);
    }
    fs::write(root.join("vpack.toml"), config(&uv)).unwrap();
    let invoke = |temp: &str| {
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(root)
            .env("TMPDIR", root.join(temp))
            .arg("build")
            .output()
            .unwrap()
    };
    let output = invoke("safe-tmp");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(root.join("out/app")).unwrap(), b"built");
    let output = invoke("project/tmp");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_dir(root.join("project/tmp")).unwrap().count(), 0);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_refuses_project_and_hardlink_writes_before_any_builder() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(root.join("project/main.py"), "import helper\n").unwrap();
    fs::write(root.join("project/helper.py"), "source remains\n").unwrap();
    let fake = root.join("fake-uv");
    fs::write(&fake, "#!/bin/sh\nprintf invoked > uv-marker\nwhile [ $# -gt 0 ]; do if [ \"$1\" = --distpath ]; then shift; mkdir -p \"$1\"; printf built > \"$1/vpack-uv-artifact\"; fi; shift; done\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(root.join("project"), root.join("alias")).unwrap();
    fs::hard_link(root.join("project/helper.py"), root.join("hardlink")).unwrap();
    let earlier = "[[artifact]]\nid='earlier'\npath='earlier'\n[artifact.build]\ntool='command'\nargv='touch marker'\n";
    for destination in [
        "project/helper.py",
        "alias/helper.py",
        "hardlink",
        "alias/new-file",
    ] {
        let body = format!(
            "{earlier}[[artifact]]\nid='app'\npath='{destination}'\nrebuild=true\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
            fake.display(),
            root.join("python").display()
        );
        fs::write(root.join("vpack.toml"), config(&body)).unwrap();
        let result = run(root, &["build"]);
        assert!(!result.status.success(), "{destination}");
        assert!(!root.join("marker").exists());
        assert!(!root.join("project/uv-marker").exists());
        assert_eq!(
            fs::read(root.join("project/helper.py")).unwrap(),
            b"source remains\n"
        );
    }
    fs::remove_file(root.join("hardlink")).unwrap();
    let other_write = earlier.replace("path='earlier'", "path='project/helper.py'\nrebuild=true");
    let body = format!(
        "{other_write}[[artifact]]\nid='app'\npath='outside-artifact'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&body)).unwrap();
    let result = run(root, &["build"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("inside an active uv project"));
    assert!(!root.join("marker").exists());
    assert_eq!(
        fs::read(root.join("project/helper.py")).unwrap(),
        b"source remains\n"
    );
    let body = format!(
        "[[artifact]]\nid='app'\npath='project/helper.py'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&body)).unwrap();
    success(root, &["build"]);
    assert_eq!(
        fs::read(root.join("project/helper.py")).unwrap(),
        b"source remains\n"
    );
    let safe = body.replace("project/helper.py", "outside-artifact");
    fs::write(root.join("vpack.toml"), config(&safe)).unwrap();
    success(root, &["build"]);
    assert_eq!(fs::read(root.join("outside-artifact")).unwrap(), b"built");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_failure_diagnostics_are_explicit_and_app_status_is_sanitized() {
    use std::os::unix::{fs::PermissionsExt, process::ExitStatusExt};
    let error = vaelpack_plan::Error::UvFailed {
        status: std::process::ExitStatus::from_raw(42 << 8),
        diagnostics: Some(b"synthetic-private-marker".to_vec()),
        capture_incomplete: false,
    };
    assert!(!error.to_string().contains("synthetic-private-marker"));
    assert!(error.to_string().contains("42"));
    let status = vaelpack::build_error_status(&error);
    assert!(status.contains("reproduce in the CLI with VPACK_UV_DIAGNOSTICS=1"));
    assert!(!status.contains("synthetic-private-marker"));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vpack.toml");
    fs::write(&path, config("")).unwrap();
    let plan = vaelpack_plan::load(&path).unwrap();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 4)).unwrap();
    let mut scroll = 0;
    terminal
        .draw(|frame| vaelpack::render_plan(frame, &plan, &status, &mut scroll, 1))
        .unwrap();
    let rendered = terminal.backend().to_string();
    assert!(rendered.contains("reproduce in the CLI with VPACK_UV_DIAGNOSTICS=1"));
    assert!(!rendered.contains("synthetic-private-marker"));
    assert_eq!(
        error.uv_diagnostics(),
        Some(b"synthetic-private-marker".as_slice())
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(root.join("project/main.py"), "pass\n").unwrap();
    let fake = root.join("fake-uv");
    fs::write(
        &fake,
        "#!/bin/sh\necho synthetic-private-marker >&2\nexit 42\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let body = format!(
        "[[artifact]]\nid='app'\npath='outside'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&body)).unwrap();
    for enabled in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vpack"));
        command.current_dir(root).arg("build");
        if enabled {
            command.env("VPACK_UV_DIAGNOSTICS", "1");
        } else {
            command.env_remove("VPACK_UV_DIAGNOSTICS");
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("42"));
        assert!(stderr.contains("reproduce in the CLI with VPACK_UV_DIAGNOSTICS=1"));
        assert_eq!(stderr.contains("synthetic-private-marker"), enabled);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_verbose_diagnostics_are_drained_and_bounded() {
    use std::{
        io::Seek as _,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(root.join("project/main.py"), "pass\n").unwrap();
    let fake = root.join("fake-uv");
    fs::write(&fake, "#!/bin/sh\n(yes stdout-marker | head -c 300000) &\n(yes stderr-marker | head -c 300000 >&2) &\nwait\nexit 42\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let body = format!(
        "[[artifact]]\nid='app'\npath='outside'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&body)).unwrap();
    for enabled in [false, true] {
        let mut stderr = tempfile::tempfile().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_vpack"));
        command
            .current_dir(root)
            .arg("build")
            .stderr(stderr.try_clone().unwrap());
        if enabled {
            command.env("VPACK_UV_DIAGNOSTICS", "1");
        } else {
            command.env_remove("VPACK_UV_DIAGNOSTICS");
        }
        let mut child = command.spawn().unwrap();
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(!status.success());
                break;
            }
            if start.elapsed() > Duration::from_secs(15) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("verbose uv output did not drain");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        stderr.rewind().unwrap();
        let mut output = Vec::new();
        stderr.read_to_end(&mut output).unwrap();
        assert!(output.len() <= 65536 + 512);
        assert!(String::from_utf8_lossy(&output).contains("42"));
        assert_eq!(
            String::from_utf8_lossy(&output).contains("uv diagnostics incomplete or truncated"),
            enabled
        );
        assert_eq!(
            output
                .windows(13)
                .any(|part| part == b"stdout-marker" || part == b"stderr-marker"),
            enabled
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn uv_diagnostics_return_when_descendant_keeps_pipe_open() {
    use std::{
        io::Seek as _,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };
    struct Descendant(std::path::PathBuf);
    impl Drop for Descendant {
        fn drop(&mut self) {
            if let Ok(pid) = fs::read_to_string(&self.0)
                && pid.trim().bytes().all(|byte| byte.is_ascii_digit())
            {
                let _ = Command::new("kill").arg(pid.trim()).status();
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("project")).unwrap();
    fs::write(root.join("project/main.py"), "pass\n").unwrap();
    let fake = root.join("fake-uv");
    fs::write(&fake, "#!/bin/sh\nsleep 30 &\nprintf '%s' \"$!\" > child-pid\nprintf 'parent-marker\\n' >&2\nexit 42\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let _descendant = Descendant(root.join("project/child-pid"));
    let body = format!(
        "[[artifact]]\nid='app'\npath='outside'\n[artifact.build]\ntool='uv'\nentry='main.py'\n[artifact.build.uv]\nexecutable='{}'\npython='{}'\nproject='project'\n",
        fake.display(),
        root.join("python").display()
    );
    fs::write(root.join("vpack.toml"), config(&body)).unwrap();
    let mut stderr = tempfile::tempfile().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(root)
        .arg("build")
        .env("VPACK_UV_DIAGNOSTICS", "1")
        .stderr(stderr.try_clone().unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        if start.elapsed() > Duration::from_secs(5) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("uv diagnostics waited for a descendant");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(root.join("project/child-pid").is_file());
    stderr.rewind().unwrap();
    let mut output = String::new();
    stderr.read_to_string(&mut output).unwrap();
    assert!(output.contains("parent-marker"));
    assert!(output.contains("42"));
    assert!(output.contains("uv diagnostics incomplete or truncated"));
}
