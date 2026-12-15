//! Execution coverage for generated local and checksummed release installers.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const LOCAL_SH: &str = "dist/install.sh";
const LOCAL_PS: &str = "dist/install.ps1";
const REMOTE_SH: &str = "dist/my-app-1.2.3-install.sh";
const REMOTE_PS: &str = "dist/my-app-1.2.3-install.ps1";
const PINNED_PS: &str = "dist/pinned.ps1";
const CONFIG: &str = r"
schema = 1
[project]
name = 'my-app'
version = '1.2.3'
[[artifact]]
id = 'app'
path = 'my-app'
[[artifact]]
id = 'win'
path = 'my-app.exe'
[[package]]
format = 'install.sh'
artifacts = ['app']
[[package]]
format = 'install.ps1'
artifacts = ['app']
[[package]]
format = 'tar.gz'
name_template = 'my-app-1.2.3-linux-amd64-glibc'
artifacts = ['app']
[[package]]
format = 'zip'
name_template = 'my-app-1.2.3-windows-amd64'
artifacts = ['win']
[[package]]
format = 'remote-sh'
artifacts = []
[package.remote_installer]
base_url = 'https://example.org/download'
version = 'latest'
targets = ['linux-amd64-glibc', 'linux-arm64-glibc', 'macos-arm64', 'windows-amd64']
[[package]]
format = 'remote-ps1'
artifacts = []
[package.remote_installer]
base_url = 'https://example.org/download'
[[package]]
format = 'remote-ps1'
name_template = 'pinned.ps1'
artifacts = []
[package.remote_installer]
url = 'https://example.org/raw'
sha256 = '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824'
name = 'my-app'
[checksum]
algorithms = ['sha256']
name_template = 'SHA256SUMS.txt'
";
const PAYLOAD: &[u8] = b"#!/bin/sh\n: > \"$MARKER\"\n";
const DEFAULT_ENV: &[&str] = &[
    "ARCH",
    "XDG_BIN_HOME",
    "MY_APP_ARCH",
    "MY_APP_BASE_URL",
    "MY_APP_BIN_NAME",
    "MY_APP_INSTALL_DIR",
    "MY_APP_LIBC",
    "MY_APP_OS",
    "MY_APP_SYSTEM_BIN_DIR",
    "MY_APP_VERSION",
];

fn package(root: &Path, config: &str) -> Output {
    fs::write(root.join("vpack.toml"), config).unwrap();
    fs::write(root.join("my-app"), PAYLOAD).unwrap();
    fs::write(root.join("my-app.exe"), PAYLOAD).unwrap();
    Command::new(env!("CARGO_BIN_EXE_vpack"))
        .current_dir(root)
        .arg("package")
        .output()
        .unwrap()
}

fn expect_ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn expect_error(output: &Output, message: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    expect_ok(package(root.path(), CONFIG));
    root
}

fn clean_env(command: &mut Command, root: &Path) {
    command
        .current_dir(root)
        .env("MARKER", root.join("executed"));
    for name in DEFAULT_ENV {
        command.env_remove(name);
    }
}

fn assert_payload(dir: &Path, filename: &str) {
    assert_eq!(fs::read(dir.join(filename)).unwrap(), PAYLOAD);
}

#[cfg(unix)]
fn tool_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    })
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start_plain_listener() -> (
    u16,
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_count = Arc::clone(&count);
    let thread_stop = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        while !thread_stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok(_) => {
                    thread_count.fetch_add(1, Ordering::SeqCst);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (port, count, stop, handle)
}

fn wait_for_file(path: &Path, child: &mut Child) -> bool {
    for _ in 0..100 {
        if path.exists() {
            return true;
        }
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return path.exists();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    path.exists()
}

#[cfg(unix)]
fn start_tls_redirect_server(
    root: &Path,
    _interpreter: &str,
    plain_port: u16,
) -> (u16, Child, PathBuf) {
    let openssl =
        tool_path("openssl").expect("openssl is required on Unix for the real HTTPS redirect test");
    let python3 =
        tool_path("python3").expect("python3 is required on Unix for the real HTTPS redirect test");
    let cert = root.join("tls-cert.pem");
    let key = root.join("tls-key.pem");
    let cert_out = Command::new(&openssl)
        .args(["req", "-x509", "-newkey", "rsa:2048", "-keyout"])
        .arg(&key)
        .args(["-out"])
        .arg(&cert)
        .args([
            "-days",
            "1",
            "-nodes",
            "-subj",
            "/CN=127.0.0.1",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
        ])
        .output()
        .expect("failed to run openssl to create the loopback TLS certificate");
    assert!(
        cert_out.status.success(),
        "openssl certificate generation failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cert_out.stdout),
        String::from_utf8_lossy(&cert_out.stderr)
    );
    let tls_port = free_port();
    let ready = root.join("tls-ready");
    let count = root.join("tls-count");
    let script = root.join("tls-server.py");
    fs::write(
        &script,
        r#"import ssl, socket, sys
port = int(sys.argv[1])
plain = sys.argv[2]
cert = sys.argv[3]
key = sys.argv[4]
ready = sys.argv[5]
count = sys.argv[6]
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(cert, key)
srv = socket.socket()
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("127.0.0.1", port))
srv.listen(5)
open(ready, "w").write("ready")
while True:
    try:
        conn, _ = srv.accept()
    except Exception:
        break
    try:
        tls = ctx.wrap_socket(conn, server_side=True)
        data = b""
        while b"\r\n\r\n" not in data and len(data) < 65536:
            data += tls.recv(4096)
        open(count, "a").write("req\n")
        tls.sendall(f"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{plain}/archive\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".encode())
        tls.close()
    except Exception:
        pass
"#,
    )
    .expect("failed to write the Python TLS redirect server script");
    let log_path = root.join("tls-server.stderr.log");
    let log_file = fs::File::create(&log_path).expect("failed to create TLS server log file");
    let log_file_err = log_file
        .try_clone()
        .expect("failed to clone TLS server log file handle");
    let mut child = Command::new(&python3)
        .arg(&script)
        .arg(tls_port.to_string())
        .arg(plain_port.to_string())
        .arg(&cert)
        .arg(&key)
        .arg(&ready)
        .arg(&count)
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(log_file_err))
        .spawn()
        .expect("failed to start the Python TLS redirect server");
    if wait_for_file(&ready, &mut child) {
        (tls_port, child, count)
    } else {
        let _ = child.kill();
        let _ = child.wait();
        let diagnostics = fs::read_to_string(&log_path).unwrap_or_default();
        panic!(
            "Python TLS redirect server ({}) failed to become ready on Unix; \
             diagnostics from {}:\n{diagnostics}",
            script.display(),
            log_path.display()
        );
    }
}

#[cfg(windows)]
const WINDOWS_TLS_SERVER_PS1: &str = r#"param([int]$Port,[int]$PlainPort,[string]$ReadyFile,[string]$CountFile,[string]$CertFile)
$ErrorActionPreference='Stop'
$listener=$null; $cert=$null; $raw=$null; $rsa=$null
try {
$rsa = [System.Security.Cryptography.RSA]::Create(2048)
$req = [System.Security.Cryptography.X509Certificates.CertificateRequest]::new(
    "CN=127.0.0.1",
    $rsa,
    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
    [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
)
$san = [System.Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()
$san.AddIpAddress([Net.IPAddress]::Loopback)
$req.CertificateExtensions.Add($san.Build())
$raw = $req.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-5), [DateTimeOffset]::UtcNow.AddHours(1))
$pfx = $raw.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, "pw")
$cert = $null
try {
    $cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
        $pfx, "pw",
        [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet -bor
        [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::Exportable
    )
} catch {
    $cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
        $pfx, "pw",
        [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::MachineKeySet -bor
        [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::Exportable
    )
}
[IO.File]::WriteAllText($CertFile, "-----BEGIN CERTIFICATE-----`n" + [Convert]::ToBase64String($raw.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert), 'InsertLineBreaks') + "`n-----END CERTIFICATE-----`n")
$listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,$Port); $listener.Start()
[IO.File]::WriteAllText($ReadyFile,'ready')
while($true){
$client=$listener.AcceptTcpClient()
try{
$ssl=[Net.Security.SslStream]::new($client.GetStream(),$false)
$ssl.AuthenticateAsServer($cert,$false,[Security.Authentication.SslProtocols]::Tls12,$false)
$reader=[IO.StreamReader]::new($ssl)
$line=$reader.ReadLine()
while($null -ne $line -and $line -ne ''){ $line=$reader.ReadLine() }
[IO.File]::AppendAllText($CountFile,"req`n")
$resp="HTTP/1.1 302 Found`r`nLocation: http://127.0.0.1:$PlainPort/archive`r`nContent-Length: 0`r`nConnection: close`r`n`r`n"
$bytes=[Text.Encoding]::ASCII.GetBytes($resp)
$ssl.Write($bytes,0,$bytes.Length); $ssl.Flush(); $ssl.Dispose()
} catch {} finally { try{$client.Close()}catch{} }
}
} finally {
if($null -ne $listener){ $listener.Stop() }
if($null -ne $cert){ $cert.Dispose() }
if($null -ne $raw){ $raw.Dispose() }
if($null -ne $rsa){ $rsa.Dispose() }
}
"#;

#[cfg(windows)]
fn start_tls_redirect_server(
    root: &Path,
    interpreter: &str,
    plain_port: u16,
) -> (u16, Child, PathBuf) {
    let tls_port = free_port();
    let ready = root.join("tls-ready");
    let count = root.join("tls-count");
    let script = root.join("tls-server.ps1");
    let cert_pem = root.join("tls-cert.pem");
    fs::write(&script, WINDOWS_TLS_SERVER_PS1)
        .expect("failed to write the PowerShell TLS redirect server script");
    let log_path = root.join("tls-server.stderr.log");
    let log_file = fs::File::create(&log_path).expect("failed to create TLS server log file");
    let log_file_err = log_file
        .try_clone()
        .expect("failed to clone TLS server log file handle");
    let mut command = Command::new(interpreter);
    command.args(["-NoProfile", "-NonInteractive"]);
    command.args(["-ExecutionPolicy", "Bypass"]);
    let mut child = command
        .arg("-File")
        .arg(&script)
        .args([
            "-Port",
            &tls_port.to_string(),
            "-PlainPort",
            &plain_port.to_string(),
        ])
        .arg("-ReadyFile")
        .arg(&ready)
        .arg("-CountFile")
        .arg(&count)
        .arg("-CertFile")
        .arg(&cert_pem)
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(log_file_err))
        .spawn()
        .unwrap_or_else(|err| {
            panic!("failed to start the PowerShell TLS redirect server with {interpreter}: {err}")
        });
    if wait_for_file(&ready, &mut child) {
        (tls_port, child, count)
    } else {
        let _ = child.kill();
        let _ = child.wait();
        let diagnostics = fs::read_to_string(&log_path).unwrap_or_default();
        panic!(
            "PowerShell TLS redirect server ({}) failed to become ready via {interpreter} \
             on Windows; diagnostics from {}:\n{diagnostics}",
            script.display(),
            log_path.display()
        );
    }
}

#[cfg(not(any(unix, windows)))]
fn start_tls_redirect_server(
    _root: &Path,
    _interpreter: &str,
    _plain_port: u16,
) -> (u16, Child, PathBuf) {
    panic!("real HTTPS redirect tests are supported only on Unix and Windows")
}

#[test]
fn cli_version_flags_print_name_and_version() {
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_vpack"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            format!("vpack {}", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn installer_outputs_coexist_and_powershell_contains_required_guards() {
    let root = fixture();
    let root = root.path();
    for script in [LOCAL_PS, REMOTE_PS, PINNED_PS] {
        let text = fs::read_to_string(root.join(script)).unwrap();
        assert!(text.starts_with("#!/usr/bin/env pwsh\n#Requires -Version 5.1\n"));
        for word in ["XDG_BIN_HOME", "MY_APP", "ReparsePoint", "ProgramFiles"] {
            assert!(text.contains(word), "{script}: {word}");
        }
    }
    let remote = fs::read_to_string(root.join(REMOTE_PS)).unwrap();
    for word in [
        "Get-FileHash",
        "Unblock-File",
        "Install-VerifiedPayload",
        "ZipArchiveEntry",
        "possible traversal",
        "$FullPath.StartsWith($Root, $Comparison)",
        "AllowAutoRedirect = $false",
        "Tls12",
    ] {
        assert!(remote.contains(word), "{word}");
    }
    let sums = fs::read_to_string(root.join("dist/SHA256SUMS.txt")).unwrap();
    for asset in [
        "my-app-1.2.3-linux-amd64-glibc.tar.gz",
        "my-app-1.2.3-windows-amd64.zip",
        "my-app-1.2.3-install.sh",
        "my-app-1.2.3-install.ps1",
    ] {
        assert!(sums.contains(asset));
    }
}

#[test]
fn installer_metadata_and_output_collisions_fail_before_writes() {
    for config in [
        CONFIG.replacen("https://example.org/download", "http://example.org", 1),
        CONFIG.replacen(
            "https://example.org/download",
            "https://user@example.org",
            1,
        ),
        CONFIG.replacen(
            "https://example.org/download",
            "https://example.org/?token=x",
            1,
        ),
        CONFIG.replacen("https://example.org/download", "https://example.org/#x", 1),
        CONFIG.replacen(
            "version = 'latest'",
            "archive_template = '../{name}.{ext}'",
            1,
        ),
        CONFIG.replacen("version = 'latest'", "env_prefix = 'lower-case'", 1),
        CONFIG.replacen(
            "format = 'remote-sh'",
            "format = 'remote-sh'\nname_template = 'install.sh'",
            1,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let result = package(root.path(), &config);
        assert!(!result.status.success());
        assert!(!root.path().join("dist").exists());
    }
}

fn powershells() -> Vec<&'static str> {
    let interpreters: Vec<_> = ["pwsh", "powershell.exe"]
        .into_iter()
        .filter(|name| {
            Command::new(name)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$PSVersionTable.PSVersion",
                ])
                .output()
                .is_ok_and(|out| out.status.success())
        })
        .collect();
    #[cfg(windows)]
    assert!(
        !interpreters.is_empty(),
        "PowerShell is required on Windows: install pwsh or powershell.exe"
    );
    interpreters
}

fn ps(root: &Path, interpreter: &str, script: &str) -> Command {
    let mut command = Command::new(interpreter);
    command.args(["-NoProfile", "-NonInteractive"]);
    if cfg!(windows) {
        command.args(["-ExecutionPolicy", "Bypass"]);
    }
    command.arg("-File").arg(root.join(script));
    clean_env(&mut command, root);
    command
}

fn ps_local(root: &Path, interpreter: &str) {
    let preview = root.join("no-write");
    for option in ["-Check", "-DryRun"] {
        let output = expect_ok(
            ps(root, interpreter, LOCAL_PS)
                .args([option, "-BinDir"])
                .arg(&preview)
                .output()
                .unwrap(),
        );
        assert!(output.contains("no-write"));
    }
    assert_self_test(ps(root, interpreter, LOCAL_PS), "-SelfTest", root);
    assert!(!preview.exists());

    let xdg = root.join("XDG [literal]");
    let app = root.join("app-bin");
    let direct = root.join("direct");
    let prefix = root.join("prefix");
    let system = root.join("global");
    for (flag, dir, filename) in [
        ("xdg", xdg.clone(), "my-app"),
        ("env", app.clone(), "renamed"),
        ("-InstallDir", direct, "cli-name"),
        ("-Prefix", prefix.join("bin"), "my-app"),
        ("-System", system.clone(), "my-app"),
    ] {
        let mut command = ps(root, interpreter, LOCAL_PS);
        command.env("XDG_BIN_HOME", &xdg);
        if flag != "xdg" {
            command.env("MY_APP_INSTALL_DIR", &app);
        }
        match flag {
            "env" => {
                command.env("MY_APP_BIN_NAME", filename);
            }
            "-InstallDir" => {
                command
                    .args([flag])
                    .arg(&dir)
                    .arg("-Prefix")
                    .arg(&prefix)
                    .args(["-System", "-BinName", filename]);
            }
            "-Prefix" => {
                command.arg(flag).arg(&prefix).arg("-System");
            }
            "-System" => {
                command.arg(flag).env("MY_APP_SYSTEM_BIN_DIR", &system);
            }
            _ => {}
        }
        expect_ok(command.output().unwrap());
        assert_payload(&dir, filename);
    }
    // Preserve replacement behaviour for a previously installed local binary.
    expect_ok(
        ps(root, interpreter, LOCAL_PS)
            .arg("-Prefix")
            .arg(&prefix)
            .output()
            .unwrap(),
    );

    if cfg!(windows) {
        let local = root.join("LocalAppData");
        expect_ok(
            ps(root, interpreter, LOCAL_PS)
                .env("LOCALAPPDATA", &local)
                .output()
                .unwrap(),
        );
        assert_payload(&local.join("Programs").join("bin"), "my-app");
    } else {
        let home = root.join("home");
        expect_ok(
            ps(root, interpreter, LOCAL_PS)
                .env("HOME", &home)
                .output()
                .unwrap(),
        );
        assert_payload(&home.join(".local/bin"), "my-app");
    }

    #[cfg(unix)]
    ps_local_rejects_symlinks(root, interpreter, &xdg);
    #[cfg(windows)]
    ps_local_rejects_junction(root, interpreter, &xdg);
}

#[cfg(windows)]
fn ps_local_rejects_junction(root: &Path, interpreter: &str, xdg: &Path) {
    let link = root.join("ps-junction");
    expect_ok(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(xdg)
            .output()
            .unwrap(),
    );
    expect_error(
        &ps(root, interpreter, LOCAL_PS)
            .arg("-InstallDir")
            .arg(link.join("nested"))
            .output()
            .unwrap(),
        "reparse point",
    );
    fs::remove_dir(link).unwrap();
    assert!(!xdg.join("nested").exists());
}

#[cfg(unix)]
fn ps_local_rejects_symlinks(root: &Path, interpreter: &str, xdg: &Path) {
    use std::os::unix::fs::symlink;

    let link = root.join("ps-link");
    symlink(xdg, &link).unwrap();
    expect_error(
        &ps(root, interpreter, LOCAL_PS)
            .arg("-InstallDir")
            .arg(&link)
            .output()
            .unwrap(),
        "reparse point",
    );
    symlink(root.join("missing"), xdg.join("dangling")).unwrap();
    expect_error(
        &ps(root, interpreter, LOCAL_PS)
            .env("XDG_BIN_HOME", xdg)
            .args(["-BinName", "dangling"])
            .output()
            .unwrap(),
        "reparse point",
    );
}

#[test]
fn powershell_local_and_release_installers() {
    let interpreters = powershells();
    for interpreter in interpreters {
        ps_execution(interpreter);
    }
}

fn assert_self_test(mut command: Command, flag: &str, root: &Path) {
    let untouched = root.join("self-test-no-install");
    assert!(
        expect_ok(
            command
                .arg(flag)
                .env("MY_APP_INSTALL_DIR", &untouched)
                .env("MY_APP_BIN_NAME", "../invalid")
                .output()
                .unwrap()
        )
        .contains("Self-test passed")
    );
    assert!(!untouched.exists());
}

fn ps_execution(interpreter: &str) {
    let root = fixture();
    let root = root.path();
    ps_local(root, interpreter);

    let dest = root.join("remote-xdg");
    let checked = expect_ok(
        ps(root, interpreter, REMOTE_PS)
            .args(["-Check", "-Os", "windows", "-Version", "v2.3.4"])
            .env("XDG_BIN_HOME", &dest)
            .env("ARCH", "x64")
            .env("MY_APP_ARCH", "arm64")
            .env("MY_APP_VERSION", "0.0.0")
            .output()
            .unwrap(),
    );
    assert!(checked.contains("/v2.3.4/my-app-2.3.4-windows-amd64.zip"));
    assert!(checked.contains("remote-xdg"));
    assert!(checked.contains("my-app.exe"));
    assert!(!dest.exists());
    let checked = expect_ok(
        ps(root, interpreter, REMOTE_PS)
            .args([
                "-DryRun", "-Os", "linux", "-Arch", "aarch64", "-Libc", "musl", "-System",
            ])
            .env("ARCH", "x64")
            .env("MY_APP_SYSTEM_BIN_DIR", root.join("remote-system"))
            .output()
            .unwrap(),
    );
    assert!(checked.contains("linux-arm64-musl.tar.gz"));
    assert!(checked.contains("remote-system"));
    expect_error(
        &ps(root, interpreter, REMOTE_PS)
            .args(["-BaseUrl", "http://example.org", "-Check"])
            .output()
            .unwrap(),
        "Invalid HTTPS base URL",
    );
    assert_self_test(ps(root, interpreter, REMOTE_PS), "-SelfTest", root);
    assert_self_test(ps(root, interpreter, PINNED_PS), "-SelfTest", root);
    let pinned = expect_ok(
        ps(root, interpreter, PINNED_PS)
            .args(["-Check", "-Prefix"])
            .arg(root.join("pinned-prefix"))
            .output()
            .unwrap(),
    );
    assert!(pinned.contains("https://example.org/raw"));
    assert!(pinned.contains("pinned-prefix"));
    ps_pinned_download_guards(root, interpreter);
    ps_github_latest_install(root, interpreter);
    ps_release_zip_install(root, interpreter);
    #[cfg(any(unix, windows))]
    ps_release_rejects_tar_listing_bomb(root, interpreter);
    ps_release_https_redirect(root, interpreter);
    #[cfg(target_os = "macos")]
    ps_macos_system_aliases(root, interpreter);
    assert!(!root.join("executed").exists());
}

fn ps_pinned_download_guards(root: &Path, interpreter: &str) {
    let pinned = fs::read_to_string(root.join(PINNED_PS)).unwrap();
    let dest = root.join("no-download");
    fs::write(
        root.join("pinned-http.ps1"),
        pinned.replace("https://example.org/raw", "http://127.0.0.1:1/raw"),
    )
    .unwrap();
    expect_error(
        &ps(root, interpreter, "pinned-http.ps1")
            .arg("-InstallDir")
            .arg(&dest)
            .output()
            .unwrap(),
        "must use HTTPS",
    );
    assert!(!dest.exists());

    // Replace only the transport call; exercise the real digest, unblock and
    // install path with local bytes and the generated pinned digest.
    let mocked = pinned.replace(
        "Save-Https $PinnedUrl $File 268435456",
        "[IO.File]::Copy($env:TEST_DOWNLOAD, $File)",
    );
    assert_ne!(mocked, pinned);
    fs::write(root.join("pinned-offline.ps1"), &mocked).unwrap();
    let sample = root.join("download");
    fs::write(&sample, b"hello").unwrap();
    let run = || {
        let mut command = ps(root, interpreter, "pinned-offline.ps1");
        command
            .arg("-InstallDir")
            .arg(&dest)
            .env("TEST_DOWNLOAD", &sample);
        command
    };
    expect_ok(run().output().unwrap());
    let installed = dest.join("my-app");
    assert_eq!(fs::read(&installed).unwrap(), b"hello");
    fs::remove_dir_all(&dest).unwrap();
    fs::write(&sample, b"tampered").unwrap();
    // A checksum failure must not reach unblocking, even on Windows.
    fs::write(
        root.join("pinned-offline.ps1"),
        mocked.replace(
            "function Install-VerifiedPayload",
            "function Unblock-File { throw 'Unexpected unblock' }\nfunction Install-VerifiedPayload",
        ),
    )
    .unwrap();
    expect_error(&run().output().unwrap(), "SHA-256 mismatch");
    assert!(!dest.exists());
}

fn ps_github_latest_install(root: &Path, interpreter: &str) {
    let base = "https://github.com/neotales/demo/releases/download";
    let dest = root.join("ps-github-latest-dest");
    let checked = expect_ok(
        ps(root, interpreter, REMOTE_PS)
            .args(["-Check", "-BaseUrl", base, "-Version", "latest"])
            .arg("-InstallDir")
            .arg(&dest)
            .output()
            .unwrap(),
    );
    assert!(checked.contains(
        "Version lookup: https://github.com/neotales/demo/releases/latest/download/latest.txt (offline; latest unresolved)"
    ));
    assert!(!dest.exists());
    let release = fs::read_to_string(root.join(REMOTE_PS)).unwrap();
    let mocked = release.replace(
        "function Save-Https",
        "function Save-Https([Uri]$Uri, [string]$Path, [long]$Limit) {\n    Assert-HttpsUri $Uri\n    [IO.File]::AppendAllText($env:REQUEST_LOG, $Uri.AbsoluteUri + \"`n\")\n    [IO.File]::Copy([IO.Path]::Combine($env:TEST_RELEASE, $Uri.Segments[-1]), $Path)\n}\nfunction Unused-HttpTransport",
    );
    assert_ne!(mocked, release);
    fs::write(root.join("release-latest-offline.ps1"), &mocked).unwrap();
    let assets = root.join("release-latest-assets");
    fs::create_dir(&assets).unwrap();
    let archive = "my-app-1.2.3-windows-amd64.zip";
    fs::copy(root.join("dist").join(archive), assets.join(archive)).unwrap();
    let digest = vaelpack_checksum::hash("sha256", &assets.join(archive)).unwrap();
    fs::write(
        assets.join("SHA256SUMS.txt"),
        format!("{digest}  {archive}\n"),
    )
    .unwrap();
    fs::write(assets.join("latest.txt"), "v1.2.3\n").unwrap();
    let log = root.join("ps-latest-requests");
    expect_ok(
        ps(root, interpreter, "release-latest-offline.ps1")
            .args([
                "-Version",
                "latest",
                "-Os",
                "windows",
                "-Arch",
                "amd64",
                "-InstallDir",
            ])
            .arg(&dest)
            .args(["-BaseUrl", base])
            .env("TEST_RELEASE", &assets)
            .env("REQUEST_LOG", &log)
            .output()
            .unwrap(),
    );
    assert_payload(&dest, "my-app.exe");
    let requests = fs::read_to_string(&log).unwrap();
    let expected = [
        "https://github.com/neotales/demo/releases/latest/download/latest.txt",
        "https://github.com/neotales/demo/releases/download/v1.2.3/SHA256SUMS.txt",
        "https://github.com/neotales/demo/releases/download/v1.2.3/my-app-1.2.3-windows-amd64.zip",
    ]
    .join("\n")
        + "\n";
    assert_eq!(requests, expected);
}

fn ps_release_zip_install(root: &Path, interpreter: &str) {
    let release = fs::read_to_string(root.join(REMOTE_PS)).unwrap();
    let mocked = release.replace(
        "function Save-Https",
        "function Save-Https([Uri]$Uri, [string]$Path, [long]$Limit) {
    Assert-HttpsUri $Uri
    [IO.File]::Copy([IO.Path]::Combine($env:TEST_RELEASE, $Uri.Segments[-1]), $Path)
}
function Unused-HttpTransport",
    );
    assert_ne!(mocked, release);
    let mocked = mocked.replace(
        "function Install-VerifiedPayload",
        "function Unblock-File([string]$LiteralPath) { [IO.File]::WriteAllText($env:UNBLOCK_MARKER, 'unblocked') }\nfunction Install-VerifiedPayload",
    );
    assert!(mocked.contains("UNBLOCK_MARKER"));
    fs::write(root.join("release-offline.ps1"), &mocked).unwrap();
    let assets = root.join("release-assets");
    fs::create_dir(&assets).unwrap();
    let archive = "my-app-1.2.3-windows-amd64.zip";
    fs::copy(root.join("dist").join(archive), assets.join(archive)).unwrap();
    let digest = vaelpack_checksum::hash("sha256", &assets.join(archive)).unwrap();
    let unblock_marker = root.join("unblock-marker");
    let run = |dest: &Path| {
        let mut command = ps(root, interpreter, "release-offline.ps1");
        command
            .args([
                "-Version",
                "1.2.3",
                "-Os",
                "windows",
                "-Arch",
                "amd64",
                "-InstallDir",
            ])
            .arg(dest)
            .env("TEST_RELEASE", &assets)
            .env("UNBLOCK_MARKER", &unblock_marker);
        command
    };
    // Tampered checksum into a fresh destination: no payload, no unblock.
    let bad_dest = root.join("zip-bad-dest");
    fs::write(
        assets.join("SHA256SUMS.txt"),
        format!("{:064}  {archive}\n", 0),
    )
    .unwrap();
    expect_error(&run(&bad_dest).output().unwrap(), "SHA-256 mismatch");
    assert!(!bad_dest.exists());
    assert!(!unblock_marker.exists());
    // Valid checksum into a fresh destination installs; on Windows the
    // verified payload is unblocked before installation.
    fs::write(
        assets.join("SHA256SUMS.txt"),
        format!("{digest}  {archive}\n"),
    )
    .unwrap();
    let good_dest = root.join("zip-dest");
    expect_ok(run(&good_dest).output().unwrap());
    assert_payload(&good_dest, "my-app.exe");
    if cfg!(windows) {
        assert!(
            unblock_marker.exists(),
            "Windows must unblock verified payload"
        );
    }
}

#[cfg(any(unix, windows))]
fn ps_single_quote(value: &str) -> String {
    value.replace('\'', "''")
}

#[cfg(any(unix, windows))]
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        encoded.push(char::from(ALPHABET[((triple >> 18) & 0x3f) as usize]));
        encoded.push(char::from(ALPHABET[((triple >> 12) & 0x3f) as usize]));
        if chunk.len() > 1 {
            encoded.push(char::from(ALPHABET[((triple >> 6) & 0x3f) as usize]));
        } else {
            encoded.push('=');
        }
        if chunk.len() > 2 {
            encoded.push(char::from(ALPHABET[(triple & 0x3f) as usize]));
        } else {
            encoded.push('=');
        }
    }
    encoded
}

#[cfg(any(unix, windows))]
fn ps_encoded_command(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64_encode(&bytes)
}

#[cfg(any(unix, windows))]
fn ps_read_tar_lines_rejects_uninterrupted_line(root: &Path, release: &str, interpreter: &str) {
    let end = release
        .find("function Read-TarPayload")
        .expect("release.ps1 must define Read-TarPayload after Read-TarLines");
    // Emit 16 MiB of 'a' with zero newlines, proving the byte cap kills a
    // producer stuck mid-line instead of waiting for [IO.StreamReader] ReadLine.
    let child = concat!(
        "$out=[Console]::OpenStandardOutput();",
        "$buf=[byte[]]::new(65536);",
        "for($i=0;$i -lt $buf.Length;$i++){$buf[$i]=97};",
        "try{",
        "for($i=0;$i -lt 256;$i++){$out.Write($buf,0,$buf.Length);$out.Flush()}",
        "}catch{}"
    );
    let stage = root.join("read-tar-lines-stage");
    fs::create_dir_all(&stage).unwrap();
    let script = format!(
        "{}\n\
         $Stage = '{}'\n\
         $Encoded = '{}'\n\
         try {{\n\
             Read-TarLines '{}' $Stage ('-NoProfile -EncodedCommand ' + $Encoded) | Out-Null\n\
         }} catch {{\n\
             if ($_.Exception.Message -notlike '*Archive listing exceeds size limit*') {{ throw }}\n\
             Write-Output 'Rejected uninterrupted oversized line'\n\
             exit 0\n\
         }}\n\
         throw 'Read-TarLines did not reject uninterrupted oversized line'\n",
        &release[..end],
        ps_single_quote(&stage.to_string_lossy()),
        ps_encoded_command(child),
        ps_single_quote(interpreter),
    );
    fs::write(root.join("read-tar-lines.ps1"), script).unwrap();
    let output = expect_ok(
        ps(root, interpreter, "read-tar-lines.ps1")
            .output()
            .unwrap(),
    );
    assert!(
        output.contains("Rejected uninterrupted oversized line"),
        "{output}"
    );
}

#[cfg(any(unix, windows))]
fn ps_release_rejects_tar_listing_bomb(root: &Path, interpreter: &str) {
    let release = fs::read_to_string(root.join(REMOTE_PS)).unwrap();
    let mocked = release.replace(
        "function Save-Https",
        "function Save-Https([Uri]$Uri, [string]$Path, [long]$Limit) {\n    Assert-HttpsUri $Uri\n    [IO.File]::Copy([IO.Path]::Combine($env:TEST_RELEASE, $Uri.Segments[-1]), $Path)\n}\nfunction Unused-HttpTransport",
    );
    assert_ne!(mocked, release);
    fs::write(root.join("release-listing-bomb.ps1"), &mocked).unwrap();
    ps_read_tar_lines_rejects_uninterrupted_line(root, &release, interpreter);
    let assets = root.join("listing-bomb-assets");
    fs::create_dir(&assets).unwrap();
    let archive_name = "my-app-1.2.3-linux-amd64-glibc.tar.gz";
    let archive = assets.join(archive_name);
    let run = |dest: &Path| {
        let mut command = ps(root, interpreter, "release-listing-bomb.ps1");
        command
            .args([
                "-Os",
                "linux",
                "-Arch",
                "amd64",
                "-Libc",
                "glibc",
                "-Version",
                "1.2.3",
                "-InstallDir",
            ])
            .arg(dest)
            .env("TEST_RELEASE", &assets);
        command
    };
    let write_manifest = || {
        let digest = vaelpack_checksum::hash("sha256", &archive).unwrap();
        fs::write(
            assets.join("SHA256SUMS.txt"),
            format!("{digest}  {archive_name}\n"),
        )
        .unwrap();
    };
    // Five 1,000,000-byte PAX paths stay under bsdtar's 1 MiB per-special-header
    // limit while totalling ~5 MiB of listing, tripping the 4 MiB byte cap on
    // every tar implementation.
    write_pax_long_path_tar_gz(&archive, 5, 1_000_000);
    write_manifest();
    let dest = root.join("listing-bomb-multi-pax-dest");
    expect_error(
        &run(&dest).output().unwrap(),
        "Archive listing exceeds size limit",
    );
    assert!(!dest.exists());
    // A single 4.6 MiB PAX long-path entry: GNU tar streams the oversized line
    // and trips the 4 MiB cap; bsdtar 3.8.9 rejects the >1 MiB special header
    // itself before listing. Both must fail closed.
    write_pax_long_path_tar_gz(&archive, 1, 4_600_000);
    write_manifest();
    let dest = root.join("listing-bomb-pax-dest");
    let output = run(&dest).output().unwrap();
    assert!(!output.status.success());
    assert!(!dest.exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    #[cfg(target_os = "linux")]
    assert!(
        stderr.contains("Archive listing exceeds size limit"),
        "stderr: {stderr}"
    );
    #[cfg(not(target_os = "linux"))]
    assert!(
        stderr.contains("Archive listing exceeds size limit")
            || stderr.contains("Cannot list archive"),
        "stderr: {stderr}"
    );
    // Exact entry-count boundary: 9,999 empty files plus the real executable
    // is 10,000 entries and must install. 10,001 entries must be rejected.
    write_tar_gz_named_entries(&archive, 9_999, 0);
    write_manifest();
    let dest = root.join("listing-bomb-limit-dest");
    expect_ok(run(&dest).output().unwrap());
    assert_payload(&dest, "my-app");
    write_tar_gz_named_entries(&archive, 10_000, 0);
    write_manifest();
    let dest = root.join("listing-bomb-over-dest");
    expect_error(&run(&dest).output().unwrap(), "Too many archive entries");
    assert!(!dest.exists());
    // 9,000 wide entries stay under the entry cap but exceed 4 MiB total.
    write_tar_gz_named_entries(&archive, 9_000, 495);
    write_manifest();
    let dest = root.join("listing-bomb-bytes-dest");
    expect_error(
        &run(&dest).output().unwrap(),
        "Archive listing exceeds size limit",
    );
    assert!(!dest.exists());
}

fn ps_release_https_redirect(root: &Path, interpreter: &str) {
    let (plain_port, plain_count, plain_stop, plain_thread) = start_plain_listener();
    // Panics loudly (with server diagnostics) if the real TLS server
    // cannot start; this test must never silently pass without a handshake.
    let (tls_port, mut server, tls_count_file) =
        start_tls_redirect_server(root, interpreter, plain_port);
    let release = fs::read_to_string(root.join(REMOTE_PS)).unwrap();
    // ONLY relax certificate validation for the self-signed loopback cert
    // inside Save-Https; AllowAutoRedirect, the hop loop, and Assert-HttpsUri
    // remain untouched.
    let mocked = release.replace(
        "$Client = [Net.Http.HttpClient]::new($Handler)",
        "if ($PSVersionTable.PSEdition -eq 'Desktop') {\n        if (!('TestTlsBypass' -as [type])) {\n            Add-Type 'using System.Net; public static class TestTlsBypass { public static void Allow() { ServicePointManager.ServerCertificateValidationCallback = (s, c, ch, e) => true; } }'\n        }\n        [TestTlsBypass]::Allow()\n    } else {\n        $Handler.ServerCertificateCustomValidationCallback = [Net.Http.HttpClientHandler]::DangerousAcceptAnyServerCertificateValidator\n    }\n    $Client = [Net.Http.HttpClient]::new($Handler)",
    );
    assert_ne!(mocked, release);
    assert!(mocked.contains("AllowAutoRedirect = $false"));
    let mocked = mocked.replace(
        "function Install-VerifiedPayload",
        "function Unblock-File([string]$LiteralPath) { [IO.File]::WriteAllText($env:UNBLOCK_MARKER, 'unblocked') }\nfunction Install-VerifiedPayload",
    );
    fs::write(root.join("release-redirect.ps1"), &mocked).unwrap();
    let dest = root.join("ps-redirect-dest");
    let marker = root.join("ps-redirect-unblock-marker");
    let base_url = format!("https://127.0.0.1:{tls_port}/download");
    let output = ps(root, interpreter, "release-redirect.ps1")
        .args([
            "-Version",
            "1.2.3",
            "-Os",
            "windows",
            "-Arch",
            "amd64",
            "-InstallDir",
        ])
        .arg(&dest)
        .args(["-BaseUrl", &base_url])
        .env("UNBLOCK_MARKER", &marker)
        .output()
        .unwrap();
    let _ = server.kill();
    let _ = server.wait();
    plain_stop.store(true, Ordering::SeqCst);
    let _ = plain_thread.join();
    expect_error(
        &output,
        "Download and redirect URLs must use HTTPS without credentials or fragments",
    );
    assert!(!dest.exists());
    assert!(!marker.exists());
    let https_hits = fs::read_to_string(&tls_count_file)
        .map_or(0, |s| s.lines().filter(|l| !l.is_empty()).count());
    assert!(
        https_hits >= 1,
        "real TLS server must handle the HTTPS request and return a 302 redirect to plain HTTP (https_hits >= 1)"
    );
    assert_eq!(
        plain_count.load(Ordering::SeqCst),
        0,
        "plain HTTP listener must receive no downgraded request"
    );
}

#[cfg(target_os = "macos")]
fn macos_alias_tempdirs() -> Vec<(tempfile::TempDir, std::path::PathBuf)> {
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let tmp_bin = tmp.path().join("bin");
    let mut dirs = vec![(tmp, tmp_bin)];
    let user = tempfile::tempdir().unwrap();
    let real = user.path().canonicalize().unwrap();
    if let Ok(rel) = real.strip_prefix("/private/var/folders") {
        dirs.push((user, Path::new("/var/folders").join(rel).join("bin")));
    }
    dirs
}

#[cfg(target_os = "macos")]
fn ps_macos_system_aliases(root: &Path, interpreter: &str) {
    for alias in ["/tmp", "/tmp/.", "/var", "/etc"] {
        expect_error(
            &ps(root, interpreter, "pinned-http.ps1")
                .args(["-InstallDir", alias])
                .output()
                .unwrap(),
            "reparse point",
        );
    }
    for (_temp, bin) in macos_alias_tempdirs() {
        expect_ok(
            ps(root, interpreter, LOCAL_PS)
                .arg("-InstallDir")
                .arg(&bin)
                .output()
                .unwrap(),
        );
        assert_payload(&bin, "my-app");
    }
    // Simulate a redirected alias without altering the sealed system volume.
    let script = fs::read_to_string(root.join("pinned-http.ps1")).unwrap();
    let mocked = script.replace(
        "function Get-InstallItem",
        "function Get-InstallItem([string]$Path) {
    if ($Path -ceq '/tmp') {
        return [pscustomobject]@{ Attributes = [IO.FileAttributes]::ReparsePoint;
            PSIsContainer = $true; LinkTarget = 'private/var' }
    }
    Get-RealInstallItem $Path
}
function Get-RealInstallItem",
    );
    fs::write(root.join("pinned-alias.ps1"), mocked).unwrap();
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    expect_error(
        &ps(root, interpreter, "pinned-alias.ps1")
            .arg("-InstallDir")
            .arg(tmp.path().join("bin"))
            .output()
            .unwrap(),
        "reparse point",
    );
}

#[cfg(any(unix, windows))]
fn write_pax_long_path_tar_gz(path: &Path, entry_count: u32, path_len: usize) {
    let file = fs::File::create(path).unwrap();
    let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(gzip);
    for index in 0..entry_count {
        let prefix = format!("{index:05}");
        assert!(path_len >= prefix.len());
        let long_path = format!("{prefix}{}", "a".repeat(path_len - prefix.len()));
        let mut record_len = long_path.len() + 7;
        loop {
            let total = long_path.len() + 7 + record_len.to_string().len();
            if total == record_len {
                break;
            }
            record_len = total;
        }
        let record = format!("{record_len} path={long_path}\n");
        assert_eq!(record.len(), record_len);
        let mut pax_header = tar::Header::new_ustar();
        pax_header.set_entry_type(tar::EntryType::XHeader);
        pax_header.set_mode(0o644);
        pax_header.set_size(u64::try_from(record.len()).unwrap());
        pax_header
            .set_path(format!("PaxHeaders/my-app-{index:05}"))
            .unwrap();
        pax_header.set_cksum();
        builder.append(&pax_header, record.as_bytes()).unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(0);
        header.set_path(format!("my-app-{index:05}")).unwrap();
        header.set_cksum();
        builder.append(&header, std::io::empty()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
}

#[cfg(any(unix, windows))]
fn write_tar_gz_named_entries(path: &Path, count: u32, name_repeat: usize) {
    let file = fs::File::create(path).unwrap();
    let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(gzip);
    for index in 0..count {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(0);
        let name = format!("{index:05}{}", "a".repeat(name_repeat));
        builder.append_data(&mut header, name, &[][..]).unwrap();
    }
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o755);
    header.set_size(u64::try_from(PAYLOAD.len()).unwrap());
    builder.append_data(&mut header, "my-app", PAYLOAD).unwrap();
    builder.into_inner().unwrap().finish().unwrap();
}

#[cfg(any(unix, windows))]
fn write_listing_bomb_tar_gz(path: &Path) {
    write_tar_gz_named_entries(path, 25_000, 195);
}

#[cfg(windows)]
fn locate_git_bash() -> PathBuf {
    let mut tried: Vec<PathBuf> = vec![
        PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        PathBuf::from(r"C:\Program Files\Git\usr\bin\bash.exe"),
    ];
    if let Ok(out) = Command::new("git").arg("--exec-path").output()
        && out.status.success()
    {
        let exec_path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !exec_path.is_empty() {
            let base = PathBuf::from(&exec_path);
            // `git --exec-path` -> `../../bin/bash.exe` derivation.
            tried.push(base.join("../../bin/bash.exe"));
            let mut cur: Option<&Path> = Some(&base);
            while let Some(dir) = cur {
                tried.push(dir.join("bin/bash.exe"));
                tried.push(dir.join("usr/bin/bash.exe"));
                tried.push(dir.join("mingw64/bin/bash.exe"));
                cur = dir.parent();
            }
        }
    }
    for candidate in &tried {
        if candidate.is_file() {
            return candidate.clone();
        }
    }
    panic!(
        "Git Bash is required on Windows for \
         windows_git_bash_local_and_release_installers but was not found; \
         tried: {tried:?}"
    );
}

#[cfg(windows)]
fn windows_git_bash_https_redirect(root: &Path, git_bash: &Path) {
    // Real HTTPS-to-HTTP downgrade redirect refused via Git Bash curl.
    let (plain_port, plain_count, plain_stop, plain_thread) = start_plain_listener();
    let interpreter = powershells()
        .into_iter()
        .next()
        .expect("PowerShell is required on Windows for the Git Bash TLS redirect test");
    let (tls_port, mut server, tls_count_file) =
        start_tls_redirect_server(root, interpreter, plain_port);
    let cert = root.join("tls-cert.pem");
    assert!(
        fs::read_to_string(&cert).is_ok_and(|pem| pem.contains("-----BEGIN CERTIFICATE-----")),
        "Windows TLS server must write the PEM certificate to {}",
        cert.display()
    );
    let shim = root.join("shim");
    fs::create_dir_all(&shim).unwrap();
    fs::write(
        shim.join("curl"),
        "#!/usr/bin/env bash\n\
         if [[ -x /mingw64/bin/curl ]]; then\n\
         \x20   real_curl=/mingw64/bin/curl\n\
         elif [[ -x /usr/bin/curl ]]; then\n\
         \x20   real_curl=/usr/bin/curl\n\
         else\n\
         \x20   printf '%s\\n' 'real Git curl not found under /mingw64/bin or /usr/bin' >&2\n\
         \x20   exit 127\n\
         fi\n\
         ca=$TEST_CA\n\
         if command -v cygpath >/dev/null 2>&1; then\n\
         \x20   ca=$(cygpath -w -- \"$TEST_CA\")\n\
         fi\n\
         if [[ \"${1:-}\" = -q ]]; then\n\
         \x20   shift\n\
         \x20   exec \"$real_curl\" -q --ssl-no-revoke --cacert \"$ca\" \"$@\"\n\
         else\n\
         \x20   exec \"$real_curl\" --ssl-no-revoke --cacert \"$ca\" \"$@\"\n\
         fi\n",
    )
    .unwrap();
    let shim_env = root.join("shim-env.sh");
    fs::write(
        &shim_env,
        "export PATH=\"$(cygpath -u -- \"$SHIM_DIR\"):$PATH\"\n",
    )
    .unwrap();
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let bash_path =
        std::env::join_paths(std::iter::once(shim.clone()).chain(std::env::split_paths(&path_var)))
            .expect("failed to build PATH with the curl shim directory first");
    let dest = root.join("git-bash-redirect-dest");
    let base_url = format!("https://127.0.0.1:{tls_port}/download");
    let mut command = Command::new(git_bash);
    command.arg(root.join(REMOTE_SH));
    clean_env(&mut command, root);
    command.env("HOME", root.join("home"));
    let output = command
        .args(["--base-url", &base_url, "--install-dir"])
        .arg(&dest)
        .env("PATH", &bash_path)
        .env("BASH_ENV", &shim_env)
        .env("SHIM_DIR", &shim)
        .env("TEST_CA", &cert)
        .output()
        .unwrap();
    let _ = server.kill();
    let _ = server.wait();
    plain_stop.store(true, Ordering::SeqCst);
    let _ = plain_thread.join();
    expect_error(&output, "download failed");
    assert!(!dest.exists());
    let https_hits = fs::read_to_string(&tls_count_file)
        .map_or(0, |s| s.lines().filter(|l| !l.is_empty()).count());
    assert!(
        https_hits >= 1,
        "real TLS server must handle the HTTPS request and return a 302 \
         redirect to plain HTTP (https_hits >= 1); stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(
        plain_count.load(Ordering::SeqCst),
        0,
        "plain HTTP listener must receive no downgraded request"
    );
}

#[cfg(windows)]
fn windows_offline_curl(root: &Path, stem: &str) -> (PathBuf, PathBuf) {
    let shim = root.join(format!("{stem}-shim"));
    fs::create_dir(&shim).unwrap();
    fs::write(
        shim.join("curl"),
        r#"#!/usr/bin/env bash
set -eu
[[ "$1" = -q ]] || exit 10
proto= redir= out= url=
while [[ $# -gt 0 ]]; do
    case "$1" in
        --proto) proto=$2; shift ;;
        --proto-redir) redir=$2; shift ;;
        --output) out=$2; shift ;;
        https://*) url=$1 ;;
    esac
    shift
done
[[ "$proto" = '=https' && "$redir" = '=https' ]] || exit 12
cp -- "$MOCK/${url#https://example.org/download/}" "$out"
printf 200
"#,
    )
    .unwrap();
    let bash_env = root.join(format!("{stem}-env.sh"));
    fs::write(
        &bash_env,
        "MOCK=$(cygpath -u -- \"$MOCK\"); export MOCK; \
         export PATH=\"$(cygpath -u -- \"$SHIM_DIR\"):$PATH\"\n",
    )
    .unwrap();
    (shim, bash_env)
}

#[cfg(windows)]
fn windows_git_bash_rejects_oversized_zip(root: &Path, git_bash: &Path) {
    use std::io::Write as _;
    let release = root.join("v1.2.3");
    fs::create_dir(&release).unwrap();
    let archive_name = "my-app-1.2.3-windows-amd64.zip";
    let archive = release.join(archive_name);
    {
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        writer.start_file("my-app.exe", options).unwrap();
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..130 {
            writer.write_all(&zeros).unwrap();
        }
        writer.finish().unwrap();
    }
    let digest = vaelpack_checksum::hash("sha256", &archive).unwrap();
    fs::write(
        release.join("SHA256SUMS.txt"),
        format!("{digest}  {archive_name}\n"),
    )
    .unwrap();
    let (shim, bash_env) = windows_offline_curl(root, "bomb");
    let dest = root.join("bomb-dest");
    let mut command = Command::new(git_bash);
    command.arg(root.join(REMOTE_SH));
    clean_env(&mut command, root);
    let output = command
        .args(["--version", "v1.2.3", "--os", "windows", "--install-dir"])
        .arg(&dest)
        .env("HOME", root.join("home"))
        .env("BASH_ENV", &bash_env)
        .env("SHIM_DIR", &shim)
        .env("MOCK", root)
        .output()
        .unwrap();
    expect_error(&output, "executable exceeds size limit");
    assert!(!dest.exists());
}

#[cfg(windows)]
fn windows_git_bash_rejects_listing_bomb(root: &Path, git_bash: &Path) {
    let release = root.join("v1.2.3");
    fs::create_dir_all(&release).unwrap();
    let archive_name = "my-app-1.2.3-linux-amd64-glibc.tar.gz";
    let archive = release.join(archive_name);
    write_listing_bomb_tar_gz(&archive);
    let digest = vaelpack_checksum::hash("sha256", &archive).unwrap();
    fs::write(
        release.join("SHA256SUMS.txt"),
        format!("{digest}  {archive_name}\n"),
    )
    .unwrap();
    let (shim, bash_env) = windows_offline_curl(root, "listing-bomb");
    let dest = root.join("listing-bomb-dest");
    let mut command = Command::new(git_bash);
    command.arg(root.join(REMOTE_SH));
    clean_env(&mut command, root);
    let output = command
        .args([
            "--os",
            "linux",
            "--arch",
            "amd64",
            "--libc",
            "glibc",
            "--version",
            "v1.2.3",
            "--install-dir",
        ])
        .arg(&dest)
        .env("HOME", root.join("home"))
        .env("BASH_ENV", &bash_env)
        .env("SHIM_DIR", &shim)
        .env("MOCK", root)
        .output()
        .unwrap();
    expect_error(&output, "archive listing exceeds size limit");
    assert!(!dest.exists());
}

#[cfg(windows)]
#[test]
fn windows_git_bash_local_and_release_installers() {
    let root = fixture();
    let root = root.path();
    let bash_exe = locate_git_bash();
    let git_bash = |script: &str| -> Command {
        let mut command = Command::new(&bash_exe);
        command.arg(root.join(script));
        clean_env(&mut command, root);
        command.env("HOME", root.join("home"));
        command
    };

    // 1. Local self-test (exercises the `mklink /J` junction guard).
    let out = expect_ok(git_bash(LOCAL_SH).arg("--self-test").output().unwrap());
    assert!(out.contains("Self-test passed"), "{out}");

    // 2. Local install via XDG_BIN_HOME.
    let xdg = root.join("git-bash-xdg");
    expect_ok(
        git_bash(LOCAL_SH)
            .env("XDG_BIN_HOME", &xdg)
            .output()
            .unwrap(),
    );
    assert_payload(&xdg, "my-app");

    // 3. Local system install via MY_APP_SYSTEM_BIN_DIR.
    let system = root.join("git-bash-system");
    expect_ok(
        git_bash(LOCAL_SH)
            .arg("--system")
            .env("MY_APP_SYSTEM_BIN_DIR", &system)
            .output()
            .unwrap(),
    );
    assert_payload(&system, "my-app");

    // 4. Release installer preview targets the Windows ZIP asset.
    let checked = expect_ok(git_bash(REMOTE_SH).arg("--check").output().unwrap());
    assert!(checked.contains("windows-amd64"), "{checked}");
    assert!(checked.contains(".zip"), "{checked}");

    // 5. Release self-test through the real Windows System32 tar.exe on
    // all tar and ZIP fixtures (including the ZIP symlink fixture).
    let out = expect_ok(git_bash(REMOTE_SH).arg("--self-test").output().unwrap());
    assert!(
        out.contains("Self-test passed (SHA-256, tar, and ZIP archive paths)"),
        "{out}"
    );

    windows_git_bash_https_redirect(root, &bash_exe);
    windows_git_bash_rejects_oversized_zip(root, &bash_exe);
    windows_git_bash_rejects_listing_bomb(root, &bash_exe);
    assert!(!root.join("executed").exists());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const ARCHIVE: &str = "my-app-1.2.3-linux-amd64-glibc.tar.gz";

    fn bash(root: &Path, script: &str) -> Command {
        let mut command = Command::new("bash");
        command.arg(root.join(script));
        clean_env(&mut command, root);
        command.env("HOME", root.join("home"));
        command
    }

    #[test]
    fn bash_local_destinations_and_symlinks() {
        let root = fixture();
        let root = root.path();
        assert_self_test(bash(root, LOCAL_SH), "--self-test", root);
        let lower = root.join("xdg");
        let higher = root.join("app");
        let system = root.join("system");
        let prefix = root.join("prefix\n");
        for (args, env, dir, name) in [
            (&[][..], &[][..], root.join("home/.local/bin"), "my-app"),
            (
                &[][..],
                &[("XDG_BIN_HOME", &lower)][..],
                lower.clone(),
                "my-app",
            ),
            (
                &[][..],
                &[("XDG_BIN_HOME", &lower), ("MY_APP_INSTALL_DIR", &higher)][..],
                higher.clone(),
                "my-app",
            ),
            (
                &["--system"][..],
                &[
                    ("MY_APP_INSTALL_DIR", &higher),
                    ("MY_APP_SYSTEM_BIN_DIR", &system),
                ][..],
                system.clone(),
                "my-app",
            ),
        ] {
            expect_ok(
                bash(root, LOCAL_SH)
                    .args(args)
                    .envs(env.iter().copied())
                    .output()
                    .unwrap(),
            );
            assert_payload(&dir, name);
        }
        expect_ok(
            bash(root, LOCAL_SH)
                .args(["--system", "--prefix"])
                .arg(&prefix)
                .env("MY_APP_SYSTEM_BIN_DIR", &system)
                .output()
                .unwrap(),
        );
        assert_payload(&prefix.join("bin"), "my-app");
        let direct = root.join("direct");
        expect_ok(
            bash(root, LOCAL_SH)
                .args(["--install-dir"])
                .arg(&direct)
                .arg("--prefix")
                .arg(&prefix)
                .args(["--bin-name", "literal"])
                .env("MY_APP_BIN_NAME", "ignored")
                .output()
                .unwrap(),
        );
        assert_payload(&direct, "literal");
        let preview = root.join("no-write");
        let preserved = root.join("user-directory");
        fs::create_dir(&preserved).unwrap();
        for flag in ["--check", "--dry-run"] {
            let print = expect_ok(
                bash(root, LOCAL_SH)
                    .args([flag, "--bin-dir"])
                    .arg(&preview)
                    .env("install_stage", &preserved)
                    .env("download_stage", &preserved)
                    .output()
                    .unwrap(),
            );
            assert!(print.contains("no-write"));
        }
        assert!(!preview.exists());
        assert!(preserved.is_dir());
        let link = root.join("link");
        symlink(&direct, &link).unwrap();
        expect_error(
            &bash(root, LOCAL_SH)
                .arg("--install-dir")
                .arg(link.join("."))
                .output()
                .unwrap(),
            "symlink",
        );
        symlink(root.join("missing"), direct.join("my-app")).unwrap();
        expect_error(
            &bash(root, LOCAL_SH)
                .arg("--install-dir")
                .arg(&direct)
                .output()
                .unwrap(),
            "symlink",
        );
        assert!(!root.join("missing").exists());
        assert!(!root.join("executed").exists());
    }

    fn mock_tool(root: &Path, name: &str, script: &str) {
        let path = root.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn mock_curl(root: &Path) {
        mock_tool(
            root,
            "curl",
            r#"#!/usr/bin/env bash
set -eu
[[ "$1" = -q ]] || exit 10
printf '%s\n' "$@" >> "$MOCK/curl-args"
proto= redir=
while [[ $# -gt 0 ]]; do
    case "$1" in
        --proto) proto=$2; shift ;;
        --proto-redir) redir=$2; shift ;;
        --output) out=$2; shift ;;
        https://*) url=$1 ;;
    esac
    shift
done
[[ "$proto" = '=https' && "$redir" = '=https' ]] || exit 12
printf '%s\n' "$url" >> "$MOCK/calls"
if [[ -f "$MOCK/redirect" ]]; then
    cp -- "$MOCK/redirect" "$out"
    printf 302
    exit
fi
cp -- "$MOCK/${url#https://example.org/download/}" "$out"
printf 200
"#,
        );
    }

    fn remote(root: &Path) -> Command {
        let mut cmd = bash(root, REMOTE_SH);
        let path = std::env::var_os("PATH").unwrap();
        let mock_path = std::env::join_paths(
            std::iter::once(root.to_owned()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        cmd.env("PATH", mock_path)
            .env("SYSTEM_PATH", path)
            .env("MOCK", root)
            .env("MY_APP_OS", "linux")
            .env("ARCH", "x64")
            .env("MY_APP_ARCH", "aarch64");
        cmd
    }

    fn manifest(root: &Path, assets: &[&str]) {
        let sums: String = assets
            .iter()
            .map(|name| {
                let hash = vaelpack_checksum::hash("sha256", &root.join(name)).unwrap();
                format!("{hash}  {name}\n")
            })
            .collect::<Vec<_>>()
            .concat();
        fs::write(root.join("SHA256SUMS.txt"), sums).unwrap();
    }

    #[test]
    fn bash_release_install_preview_latest_and_force() {
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        let install = root.join("xdg");
        let checked = expect_ok(
            remote(root)
                .args(["--check"])
                .env("XDG_BIN_HOME", &install)
                .output()
                .unwrap(),
        );
        assert!(checked.contains("latest unresolved"));
        assert!(checked.contains("linux-amd64-glibc"));
        let checked = expect_ok(
            remote(root)
                .args(["--dry-run", "--version", "v1.2.3"])
                .env_remove("ARCH")
                .env("MY_APP_VERSION", "latest")
                .output()
                .unwrap(),
        );
        assert!(checked.contains("/v1.2.3/my-app-1.2.3-linux-arm64-glibc.tar.gz"));
        let checked = expect_ok(
            remote(root)
                .args(["--check", "--system", "--os", "macos"])
                .env("ARCH", "aarch64")
                .env("MY_APP_VERSION", "v2.3.4")
                .env("MY_APP_SYSTEM_BIN_DIR", root.join("system"))
                .output()
                .unwrap(),
        );
        assert!(checked.contains("/v2.3.4/my-app-2.3.4-macos-arm64.tar.gz"));
        assert!(checked.contains("system"));
        assert_self_test(remote(root), "--self-test", root);
        assert!(!install.exists());
        assert!(!root.join("calls").exists());

        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        fs::write(root.join("latest.txt"), "v1.2.3\r\n").unwrap();
        fs::copy(root.join("dist").join(ARCHIVE), release.join(ARCHIVE)).unwrap();
        manifest(&release, &[ARCHIVE]);
        expect_ok(remote(root).env("XDG_BIN_HOME", &install).output().unwrap());
        assert_payload(&install, "my-app");
        fs::write(install.join("my-app"), b"original").unwrap();
        expect_error(
            &remote(root).env("XDG_BIN_HOME", &install).output().unwrap(),
            "destination exists",
        );
        expect_ok(
            remote(root)
                .args(["--version", "v1.2.3", "--force", "--install-dir"])
                .arg(&install)
                .output()
                .unwrap(),
        );
        assert_payload(&install, "my-app");
        let calls = fs::read_to_string(root.join("calls")).unwrap();
        assert_eq!(calls.matches("/latest.txt").count(), 1);
        assert_eq!(calls.matches(ARCHIVE).count(), 2);
        assert!(!root.join("executed").exists());
    }

    #[test]
    fn bash_github_latest_pointer_install() {
        let root = fixture();
        let root = root.path();
        mock_tool(
            root,
            "curl",
            r#"#!/usr/bin/env bash
set -eu
[[ "$1" = -q ]] || exit 10
proto= redir=
while [[ $# -gt 0 ]]; do
    case "$1" in
        --proto) proto=$2; shift ;;
        --proto-redir) redir=$2; shift ;;
        --output) out=$2; shift ;;
        https://*) url=$1 ;;
    esac
    shift
done
[[ "$proto" = '=https' && "$redir" = '=https' ]] || exit 12
printf '%s\n' "$url" >> "$MOCK/calls"
case "$url" in
    https://github.com/neotales/demo/releases/latest/download/latest.txt) cp -- "$MOCK/latest.txt" "$out" ;;
    https://github.com/neotales/demo/releases/download/v1.2.3/*) cp -- "$MOCK/v1.2.3/${url##*/}" "$out" ;;
    *) exit 22 ;;
esac
printf 200
"#,
        );
        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        fs::copy(root.join("dist").join(ARCHIVE), release.join(ARCHIVE)).unwrap();
        manifest(&release, &[ARCHIVE]);
        fs::write(root.join("latest.txt"), "v1.2.3\n").unwrap();
        let base = "https://github.com/neotales/demo/releases/download";
        let install = root.join("github-latest-xdg");
        let checked = expect_ok(
            remote(root)
                .args(["--check", "--base-url", base, "--version", "latest"])
                .env("XDG_BIN_HOME", &install)
                .output()
                .unwrap(),
        );
        assert!(checked.contains(
            "Version lookup: https://github.com/neotales/demo/releases/latest/download/latest.txt (offline; latest unresolved)"
        ));
        assert!(!install.exists());
        assert!(!root.join("calls").exists());
        expect_ok(
            remote(root)
                .args(["--base-url", base, "--version", "latest"])
                .env("XDG_BIN_HOME", &install)
                .output()
                .unwrap(),
        );
        assert_payload(&install, "my-app");
        let expected = [
            "https://github.com/neotales/demo/releases/latest/download/latest.txt",
            "https://github.com/neotales/demo/releases/download/v1.2.3/SHA256SUMS.txt",
            &format!("https://github.com/neotales/demo/releases/download/v1.2.3/{ARCHIVE}"),
        ]
        .join("\n")
            + "\n";
        assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), expected);
        assert!(!root.join("executed").exists());
    }

    #[test]
    fn bash_release_refuses_http_redirect() {
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        fs::write(
            root.join("redirect"),
            "Location: http://127.0.0.1:1/archive\r\n",
        )
        .unwrap();
        let dest = root.join("redirect-destination");
        expect_error(
            &remote(root)
                .arg("--install-dir")
                .arg(&dest)
                .output()
                .unwrap(),
            "download failed",
        );
        assert!(!dest.exists());
        assert_eq!(
            fs::read_to_string(root.join("calls")).unwrap(),
            "https://example.org/download/latest.txt\n"
        );
        // curl must be pinned to HTTPS for both the initial request and any
        // redirect; the mock also exits non-zero unless both flags are exact.
        let curl_args = fs::read_to_string(root.join("curl-args")).unwrap();
        let curl_arg_lines: Vec<&str> = curl_args.lines().collect();
        assert!(
            curl_arg_lines
                .windows(2)
                .any(|pair| pair == ["--proto", "=https"]),
            "{curl_args}"
        );
        assert!(
            curl_arg_lines
                .windows(2)
                .any(|pair| pair == ["--proto-redir", "=https"]),
            "{curl_args}"
        );
        assert!(
            fs::read_to_string(root.join("redirect"))
                .unwrap()
                .contains("http://"),
            "redirect fixture must downgrade to http://"
        );
    }

    fn host_has_zip_tar_tool() -> bool {
        if tool_path("bsdtar").is_some() {
            return true;
        }
        Command::new("tar")
            .arg("--version")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).starts_with("bsdtar"))
    }

    #[test]
    fn bash_zip_self_test_honest_output_and_branches() {
        let root = fixture();
        let root = root.path();
        if host_has_zip_tar_tool() {
            let out = expect_ok(bash(root, REMOTE_SH).arg("--self-test").output().unwrap());
            assert!(
                out.contains("Self-test passed (SHA-256, tar, and ZIP archive paths)"),
                "{out}"
            );
            return;
        }
        // GNU-tar-only host: honest skip message, failing closed on TestZipGood.
        let out = expect_ok(remote(root).arg("--self-test").output().unwrap());
        assert!(
            out.contains(
                "Self-test passed (SHA-256 and tar archive paths; ZIP self-test skipped: bsdtar unavailable)"
            ),
            "{out}"
        );
        // With a fake bsdtar shim the real extract_verified_payload path runs:
        // good ZIP passes, traversal/absolute/link ZIPs are rejected.
        if tool_path("python3").is_none() && tool_path("unzip").is_none() {
            return;
        }
        mock_bsdtar_zip(root);
        let out = expect_ok(remote(root).arg("--self-test").output().unwrap());
        assert!(
            out.contains("Self-test passed (SHA-256, tar, and ZIP archive paths)"),
            "{out}"
        );
    }

    #[test]
    fn bash_release_refuses_real_https_to_http_redirect() {
        let real_curl =
            tool_path("curl").expect("real curl is required for the HTTPS redirect test");
        let root = fixture();
        let root = root.path();
        let (plain_port, plain_count, plain_stop, plain_thread) = start_plain_listener();
        // Panics loudly (with server diagnostics) if the real TLS server
        // cannot start; never silently return without a TLS handshake.
        let (tls_port, mut server, tls_count_file) =
            start_tls_redirect_server(root, "unused", plain_port);
        let cert = root.join("tls-cert.pem");
        // Minimal curl wrapper: only add --cacert, exec the real system curl
        // preserving every installer flag.
        mock_tool(
            root,
            "curl",
            &format!(
                "#!/usr/bin/env bash\nexec '{}' --cacert \"$TEST_CA\" \"$@\"\n",
                real_curl.display()
            ),
        );
        let dest = root.join("real-redirect-destination");
        let base_url = format!("https://127.0.0.1:{tls_port}/download");
        let output = remote(root)
            .args([
                "--base-url",
                &base_url,
                "--version",
                "v1.2.3",
                "--install-dir",
            ])
            .arg(&dest)
            .env("TEST_CA", &cert)
            .output()
            .unwrap();
        let _ = server.kill();
        let _ = server.wait();
        plain_stop.store(true, Ordering::SeqCst);
        let _ = plain_thread.join();
        expect_error(&output, "download failed");
        assert!(!dest.exists());
        let https_hits = fs::read_to_string(&tls_count_file)
            .map_or(0, |s| s.lines().filter(|l| !l.is_empty()).count());
        assert!(
            https_hits >= 1,
            "real TLS server must handle the HTTPS request and return a 302 redirect to plain HTTP (https_hits >= 1)"
        );
        assert_eq!(
            plain_count.load(Ordering::SeqCst),
            0,
            "plain HTTP listener must receive no downgraded request"
        );
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write as _;
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn mock_bsdtar_zip(root: &Path) {
        // Minimal bsdtar stand-in backed by python3 or unzip: lists entry
        // names verbatim and streams one member, like real bsdtar would.
        mock_tool(
            root,
            "bsdtar",
            r#"#!/usr/bin/env bash
set -eu
mode=$1
archive=$2
zip_names() {
    if command -v python3 >/dev/null 2>&1; then
        python3 -c 'import sys,zipfile; print("\n".join(zipfile.ZipFile(sys.argv[1]).namelist()))' "$archive"
    else
        unzip -Z1 "$archive"
    fi
}
case "$mode" in
    -tPf) zip_names ;;
    -tvPf)
        if command -v python3 >/dev/null 2>&1; then
            python3 -c 'import sys,zipfile
for i in zipfile.ZipFile(sys.argv[1]).infolist():
    mode=(i.external_attr>>16)&0o170000
    if mode==0o120000: print(f"lrwxr-xr-x 0/0 0 1970-01-01 00:00 {i.filename} -> sample")
    elif i.filename.endswith("/"): print(f"drwxr-xr-x 0/0 0 1970-01-01 00:00 {i.filename}")
    else: print(f"-rw-r--r-- 0/0 0 1970-01-01 00:00 {i.filename}")' "$archive"
        else
            zip_names | while IFS= read -r name; do printf -- '-rw-r--r-- 0/0 0 1970-01-01 00:00 %s\n' "$name"; done
        fi
        ;;
    -xOPf)
        member=$4
        if command -v python3 >/dev/null 2>&1; then
            python3 -c 'import sys,zipfile; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))' "$archive" "$member"
        else
            unzip -p "$archive" "$member"
        fi
        ;;
    *) exit 9 ;;
esac
"#,
        );
    }

    #[test]
    fn bash_release_rejects_adversarial_zip() {
        let has_zip_tool = ["unzip", "python3"]
            .iter()
            .any(|tool| Command::new(tool).arg("--version").output().is_ok());
        if !has_zip_tool {
            return;
        }
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        mock_bsdtar_zip(root);
        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        let archive_name = "my-app-1.2.3-windows-amd64.zip";
        let archive = release.join(archive_name);
        let dest = root.join("zip-dest");
        let staged = root.join("zip-temp");
        fs::create_dir(&staged).unwrap();
        let run = || {
            let mut cmd = remote(root);
            cmd.args(["--os", "windows", "--version", "v1.2.3", "--install-dir"])
                .arg(&dest)
                .env("TMPDIR", &staged);
            cmd
        };
        // A well-formed ZIP installs through the same path.
        write_zip(&archive, &[("my-app.exe", PAYLOAD)]);
        manifest(&release, &[archive_name]);
        expect_ok(run().output().unwrap());
        assert_payload(&dest, "my-app.exe");
        fs::remove_file(dest.join("my-app.exe")).unwrap();
        for evil in ["../escape", "/abs"] {
            write_zip(&archive, &[("my-app.exe", PAYLOAD), (evil, b"x")]);
            manifest(&release, &[archive_name]);
            expect_error(&run().output().unwrap(), "unsafe archive path");
            assert!(!dest.join("my-app.exe").exists());
            assert!(!root.join("escape").exists());
            assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
        }
        assert!(!root.join("executed").exists());
    }

    #[test]
    fn bash_release_rejects_oversized_compressed_payload() {
        use std::io::Read as _;
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        let archive = release.join(ARCHIVE);
        {
            let file = fs::File::create(&archive).unwrap();
            let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(gzip);
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            header.set_size(130 * 1024 * 1024);
            builder
                .append_data(
                    &mut header,
                    "my-app",
                    std::io::repeat(0u8).take(130 * 1024 * 1024),
                )
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        manifest(&release, &[ARCHIVE]);
        let dest = root.join("bomb-dest");
        let staged = root.join("bomb-temp");
        fs::create_dir(&staged).unwrap();
        expect_error(
            &remote(root)
                .args(["--version", "v1.2.3", "--install-dir"])
                .arg(&dest)
                .env("TMPDIR", &staged)
                .output()
                .unwrap(),
            "executable exceeds size limit",
        );
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
        assert!(!root.join("executed").exists());
    }

    #[test]
    fn bash_release_rejects_listing_bomb() {
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        let archive = release.join(ARCHIVE);
        write_listing_bomb_tar_gz(&archive);
        manifest(&release, &[ARCHIVE]);
        let dest = root.join("listing-bomb-dest");
        let staged = root.join("listing-bomb-temp");
        fs::create_dir(&staged).unwrap();
        expect_error(
            &remote(root)
                .args([
                    "--os",
                    "linux",
                    "--arch",
                    "amd64",
                    "--libc",
                    "glibc",
                    "--version",
                    "v1.2.3",
                    "--install-dir",
                ])
                .arg(&dest)
                .env("TMPDIR", &staged)
                .output()
                .unwrap(),
            "archive listing exceeds size limit",
        );
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
        assert!(!root.join("executed").exists());
    }

    fn invalid_tar(archive: &Path, entry: &str, kind: tar::EntryType) {
        let file = fs::File::create(archive).unwrap();
        let gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(gzip);
        let mut header = tar::Header::new_gnu();
        header.as_mut_bytes()[..entry.len()].copy_from_slice(entry.as_bytes());
        header.set_mode(0o755);
        header.set_entry_type(kind);
        if kind.is_symlink() || kind.is_hard_link() {
            header.set_link_name("my-app").unwrap();
        }
        header.set_size(0);
        header.set_cksum();
        tar.append(&header, &[][..]).unwrap();
        let mut valid = tar::Header::new_gnu();
        valid.set_mode(0o755);
        valid.set_size(u64::try_from(PAYLOAD.len()).unwrap());
        tar.append_data(&mut valid, "my-app", PAYLOAD).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn bash_release_rejects_bad_integrity_paths_and_symlinks() {
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        mock_tool(
            root,
            "tar",
            r#"#!/usr/bin/env bash
set -eu
printf '%s\n' "$1" >> "$MOCK/tar-calls"
PATH=$SYSTEM_PATH exec tar "$@"
"#,
        );
        let release = root.join("v1.2.3");
        fs::create_dir(&release).unwrap();
        let archive = release.join(ARCHIVE);
        fs::copy(root.join("dist").join(ARCHIVE), &archive).unwrap();
        manifest(&release, &[ARCHIVE]);
        fs::write(&archive, "tampered").unwrap();
        let output = root.join("no-write");
        let staged = root.join("temp");
        fs::create_dir(&staged).unwrap();
        let run = || {
            let mut cmd = remote(root);
            cmd.arg("--install-dir")
                .arg(&output)
                .env("MY_APP_VERSION", "v1.2.3")
                .env("TMPDIR", &staged);
            cmd
        };
        expect_error(
            &run()
                .args(["--base-url", "http://example.org"])
                .output()
                .unwrap(),
            "invalid HTTPS",
        );
        assert!(!root.join("calls").exists());
        expect_error(&run().output().unwrap(), "SHA-256 mismatch");
        let tar_calls = root.join("tar-calls");
        assert!(!tar_calls.exists());
        fs::write(release.join("SHA256SUMS.txt"), "invalid manifest\n").unwrap();
        expect_error(&run().output().unwrap(), "digest not found");
        for (entry, kind, message) in [
            ("../escape", tar::EntryType::Regular, "traversal"),
            ("/abs", tar::EntryType::Regular, "traversal"),
            ("C:/drive", tar::EntryType::Regular, "traversal"),
            ("back\\slash", tar::EntryType::Regular, "traversal"),
            ("sym", tar::EntryType::Symlink, "link"),
            ("hard", tar::EntryType::Link, "link"),
        ] {
            invalid_tar(&archive, entry, kind);
            manifest(&release, &[ARCHIVE]);
            expect_error(&run().output().unwrap(), message);
            assert_eq!(fs::read_to_string(&tar_calls).unwrap(), "-tPf\n-tvPf\n");
            fs::remove_file(&tar_calls).unwrap();
        }
        assert!(!output.exists());
        assert!(!root.join("escape").exists());
        assert_eq!(fs::read_dir(&staged).unwrap().count(), 0);
        let protected = root.join("protected");
        fs::create_dir(&protected).unwrap();
        symlink(&protected, &output).unwrap();
        expect_error(&run().output().unwrap(), "symlink");
        assert_eq!(fs::read_dir(protected).unwrap().count(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bash_macos_system_aliases() {
        let root = fixture();
        let root = root.path();
        mock_curl(root);
        for alias in ["/tmp", "/tmp/.", "/var", "/etc"] {
            expect_error(
                &remote(root)
                    .args(["--install-dir", alias])
                    .output()
                    .unwrap(),
                "symlink",
            );
        }
        for (_temp, bin) in macos_alias_tempdirs() {
            expect_ok(
                bash(root, LOCAL_SH)
                    .arg("--install-dir")
                    .arg(&bin)
                    .output()
                    .unwrap(),
            );
            assert_payload(&bin, "my-app");
        }
        // Keep the real system link untouched; simulate a changed readlink result.
        mock_tool(
            root,
            "readlink",
            "#!/bin/sh\n[ \"$1\" = /tmp ] || exit 1\nprintf '/private/var\\n'\n",
        );
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        expect_error(
            &remote(root)
                .arg("--install-dir")
                .arg(temp.path().join("bin"))
                .output()
                .unwrap(),
            "unexpected macOS system symlink target",
        );
        assert!(!root.join("calls").exists());
    }
}
