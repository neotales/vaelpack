//! Remote raw executable installer behavior.
#[cfg(target_os = "linux")]
mod native {

    use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

    const HASH: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    fn make_script(root: &Path, url: &str, hash: &str, name: &str) -> bool {
        let config = format!(
            "schema=1\ndist='dist'\n[project]\nname='hello'\nversion='1'\n[[package]]\nformat='remote-sh'\nartifacts=[]\n[package.remote_installer]\nurl=\"{url}\"\nsha256=\"{hash}\"\nname=\"{name}\"\n"
        );
        fs::write(root.join("vpack.toml"), config).unwrap();
        Command::new(env!("CARGO_BIN_EXE_vpack"))
            .current_dir(root)
            .arg("package")
            .output()
            .unwrap()
            .status
            .success()
    }

    fn fake_tool(root: &Path, name: &str, contents: &str) {
        let file = root.join(name);
        fs::write(&file, contents).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn tool_path(tools: &Path) -> std::ffi::OsString {
        let path = std::env::var_os("PATH").expect("PATH is required");
        std::env::join_paths(
            std::iter::once(tools.to_path_buf()).chain(std::env::split_paths(&path)),
        )
        .unwrap()
    }

    fn fake_run(root: &Path, prefix: &Path, mode: &str) -> std::process::Output {
        Command::new("bash")
            .arg(root.join("dist/hello-1.remote-sh"))
            .arg(prefix)
            .env("PATH", tool_path(&root.join("tools")))
            .env("MODE", mode)
            .output()
            .unwrap()
    }

    #[test]
    fn remote_installer_mocked_download_is_checked_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let host = ["example", "org"].join(".");
        assert!(make_script(
            root,
            &format!("https://{host}/app"),
            HASH,
            "hello"
        ));
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        fake_tool(
            &tools,
            "uname",
            "#!/bin/sh\ncase \"$1\" in -s) echo Linux;; -m) echo \"${ARCH:-x86_64}\";; esac\n",
        );
        fake_tool(
            &tools,
            "curl",
            "#!/bin/sh\n[ \"$1\" = -q ] || exit 20\nout=\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = --output ]; then shift; out=$1; fi\n  shift\ndone\ncase \"$MODE\" in bad) printf bad > \"$out\";; large) ulimit -c 0; dd if=/dev/zero of=\"$out\" bs=1048576 count=65 2>/dev/null || exit 1;; *) printf hello > \"$out\";; esac\ncase \"$MODE\" in redirect) printf 302;; *) printf 200;; esac\n",
        );
        let prefix = root.join("a 'quoted' prefix\\\n");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        for mode in ["bad", "redirect", "large"] {
            assert!(!fake_run(root, &prefix, mode).status.success());
            assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 0);
        }
        assert!(fake_run(root, &prefix, "good").status.success());
        let installed = prefix.join("bin/hello");
        assert_eq!(fs::read(&installed).unwrap(), b"hello");
        assert_eq!(
            fs::metadata(&installed).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(!fake_run(root, &prefix, "bad").status.success());
        assert!(!fake_run(root, &prefix, "good").status.success());
        assert_eq!(fs::read(&installed).unwrap(), b"hello");
        fs::remove_file(&installed).unwrap();
        let unrelated = root.join("unrelated");
        fs::write(&unrelated, b"untouched").unwrap();
        std::os::unix::fs::symlink(&unrelated, &installed).unwrap();
        assert!(!fake_run(root, &prefix, "good").status.success());
        assert_eq!(fs::read(&unrelated).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 1);
        let mismatch = Command::new("bash")
            .arg(root.join("dist/hello-1.remote-sh"))
            .arg(&prefix)
            .env("PATH", tool_path(&tools))
            .env("ARCH", "aarch64")
            .output()
            .unwrap();
        assert!(!mismatch.status.success());
        let link = root.join("prefix-link");
        std::os::unix::fs::symlink(&prefix, &link).unwrap();
        assert!(!fake_run(root, &link, "good").status.success());
        assert!(!fake_run(root, &link.join(""), "good").status.success());
    }

    #[test]
    fn remote_installer_rejects_unsafe_configuration() {
        let host = ["example", "org"].join(".");
        for (url, hash, name) in [
            (format!("https://{host}/?token=x"), HASH, "app"),
            (format!("https://user@{host}/app"), HASH, "app"),
            (format!("https://{host}/app#x"), HASH, "app"),
            (format!("https://{host}/app"), "bad", "app"),
            (format!("https://{host}/app"), HASH, "../app"),
            (format!("https://{host}/app"), HASH, "$(touch marker)"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            assert!(!make_script(dir.path(), &url, hash, name));
            assert!(!dir.path().join("dist").exists());
            assert!(!dir.path().join("marker").exists());
        }
    }

    #[test]
    fn remote_installer_concurrent_writers_never_replace_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let host = ["example", "org"].join(".");
        assert!(make_script(
            root,
            &format!("https://{host}/app"),
            HASH,
            "hello"
        ));
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        fake_tool(
            &tools,
            "uname",
            "#!/bin/sh\ncase \"$1\" in -s) echo Linux;; -m) echo x86_64;; esac\n",
        );
        fake_tool(
            &tools,
            "curl",
            "#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do if [ \"$1\" = --output ]; then shift; out=$1; fi; shift; done\nprintf hello > \"$out\"\nprintf 200\n",
        );
        let prefix = root.join("prefix");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        let spawn = || {
            Command::new("bash")
                .arg(root.join("dist/hello-1.remote-sh"))
                .arg(&prefix)
                .env("PATH", tool_path(&tools))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut first = spawn();
        let mut second = spawn();
        let successes = [first.wait().unwrap(), second.wait().unwrap()]
            .into_iter()
            .filter(std::process::ExitStatus::success)
            .count();
        assert_eq!(successes, 1);
        assert_eq!(fs::read(prefix.join("bin/hello")).unwrap(), b"hello");
        assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 1);
    }

    #[test]
    fn remote_installer_does_not_run_downloaded_executable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let payload = root.join("payload");
        fs::write(&payload, b"#!/bin/sh\n: > \"$MARKER\"\n").unwrap();
        let output = Command::new("sha256sum").arg(&payload).output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        let host = ["example", "org"].join(".");
        assert!(make_script(
            root,
            &format!("https://{host}/app"),
            digest.split_whitespace().next().unwrap(),
            "app"
        ));
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        fake_tool(
            &tools,
            "uname",
            "#!/bin/sh\ncase \"$1\" in -s) echo Linux;; -m) echo x86_64;; esac\n",
        );
        fake_tool(
            &tools,
            "curl",
            "#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do if [ \"$1\" = --output ]; then shift; out=$1; fi; shift; done\ncp -- \"$PAYLOAD\" \"$out\"\nprintf 200\n",
        );
        let prefix = root.join("prefix");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        let marker = root.join("executed");
        let result = Command::new("bash")
            .arg(root.join("dist/hello-1.remote-sh"))
            .arg(&prefix)
            .env("PATH", tool_path(&tools))
            .env("MARKER", &marker)
            .env("PAYLOAD", &payload)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(
            fs::read(prefix.join("bin/app")).unwrap(),
            fs::read(payload).unwrap()
        );
        assert!(!marker.exists());
    }

    const TEST_PROXY: &str = r"
import socket, ssl, sys
s = socket.socket()
s.bind((socket.inet_ntoa(bytes([127, 0, 0, 1])), 0))
s.listen(1)
s.settimeout(15)
print(s.getsockname()[1], flush=True)
c, _ = s.accept()
c.settimeout(10)
data = b''
while b'\r\n\r\n' not in data:
    part = c.recv(4096)
    if not part:
        raise RuntimeError('incomplete CONNECT')
    data += part
if not data.startswith(b'CONNECT '):
    raise RuntimeError('not CONNECT')
c.sendall(b'HTTP/1.1 200 Connection established\r\n\r\n')
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(sys.argv[1], sys.argv[2])
with ctx.wrap_socket(c, server_side=True) as tls:
    data = b''
    while b'\r\n\r\n' not in data:
        part = tls.recv(4096)
        if not part:
            raise RuntimeError('incomplete request')
        data += part
    if sys.argv[3] == 'small':
        tls.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello')
    else:
        tls.sendall(b'HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n')
        sent = 0
        try:
            for _ in range(528 if sys.argv[3] == 'medium' else 1025):
                tls.sendall(b'10000\r\n' + b'x' * 65536 + b'\r\n')
                sent += 65536
            tls.sendall(b'0\r\n\r\n')
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            pass
        with open(sys.argv[4], 'w', encoding='ascii') as report:
            report.write(str(sent))
";

    fn test_certificate(key: &Path, cert: &Path, host: &str) {
        let generated = Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            ])
            .arg("-keyout")
            .arg(key)
            .arg("-out")
            .arg(cert)
            .arg("-subj")
            .arg(format!("/CN={host}"))
            .arg("-addext")
            .arg(format!("subjectAltName=DNS:{host}"))
            .output()
            .expect("openssl is required");
        assert!(generated.status.success());
    }

    struct TestServer(std::process::Child);

    impl Drop for TestServer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn start_proxy(
        proxy: &Path,
        cert: &Path,
        key: &Path,
        mode: &str,
        report: &Path,
    ) -> (TestServer, String) {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        let child = Command::new("python3")
            .arg(proxy)
            .arg(cert)
            .arg(key)
            .arg(mode)
            .arg(report)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("python3 is required");
        let mut server = TestServer(child);
        let mut port = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut port)
            .unwrap();
        let port: u16 = port.trim().parse().expect("proxy must report a port");
        let address = std::net::Ipv4Addr::LOCALHOST;
        (server, format!("http://{address}:{port}"))
    }

    /// Exercises real curl and TLS against an ephemeral local CONNECT proxy.
    /// Run with `cargo test -p vpack --test remote_installer --all-features --locked
    /// native::remote_installer_native_tls -- --ignored --exact --nocapture`.
    #[test]
    #[ignore = "native lane requires python3, openssl, curl and Linux x86-64"]
    fn remote_installer_native_tls() {
        assert_eq!(std::env::consts::ARCH, "x86_64");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let host = ["example", "org"].join(".");
        assert!(make_script(
            root,
            &format!("https://{host}/app"),
            HASH,
            "hello"
        ));
        let key = root.join("key.pem");
        let cert = root.join("cert.pem");
        test_certificate(&key, &cert, &host);
        let proxy = root.join("proxy.py");
        fs::write(&proxy, TEST_PROXY).unwrap();
        let report = root.join("server-report");
        let (mut server, proxy_url) = start_proxy(&proxy, &cert, &key, "small", &report);
        let prefix = root.join("prefix");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        let result = Command::new("bash")
            .arg(root.join("dist/hello-1.remote-sh"))
            .arg(&prefix)
            .env("https_proxy", &proxy_url)
            .env("HTTPS_PROXY", &proxy_url)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .env("CURL_CA_BUNDLE", &cert)
            .output()
            .unwrap();
        let server_status = server.0.wait().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(server_status.success());
        assert_eq!(fs::read(prefix.join("bin/hello")).unwrap(), b"hello");

        let other_key = root.join("other-key.pem");
        let other_cert = root.join("other-cert.pem");
        test_certificate(&other_key, &other_cert, &host);
        let (mut server, proxy_url) = start_proxy(&proxy, &cert, &key, "small", &report);
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        let curl = Command::new("which")
            .arg("curl")
            .output()
            .expect("which is required");
        assert!(curl.status.success(), "curl is required");
        let curl = String::from_utf8(curl.stdout).unwrap();
        let curl = curl.trim();
        let curl_log = root.join("curl-stderr");
        let curl_status = root.join("curl-status");
        fake_tool(
            &tools,
            "curl",
            "#!/usr/bin/env bash\n[ \"$1\" = -q ] || exit 99\nshift\nout=\nargs=()\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = --max-filesize ] && [ \"${CURL_TEST_NO_LIMIT:-}\" = 1 ]; then shift 2; continue; fi\n  if [ \"$1\" = --output ]; then out=$2; fi\n  args+=(\"$1\")\n  shift\ndone\nawk '/^Max file size/ { print $4, $5 }' /proc/$$/limits > \"$CURL_LIMIT\"\nulimit -c 0\n\"$REAL_CURL\" -q --show-error \"${args[@]}\" 2>\"$CURL_LOG\"\nstatus=$?\nif [ -f \"$out\" ]; then wc -c < \"$out\" > \"$CURL_SIZE\"; fi\nprintf '%s' \"$status\" > \"$CURL_STATUS\"\nexit \"$status\"\n",
        );
        let prefix = root.join("untrusted-prefix");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        let result = Command::new("bash")
            .arg(root.join("dist/hello-1.remote-sh"))
            .arg(&prefix)
            .env("https_proxy", &proxy_url)
            .env("HTTPS_PROXY", &proxy_url)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .env("CURL_CA_BUNDLE", &other_cert)
            .env("PATH", tool_path(&tools))
            .env("REAL_CURL", curl)
            .env("CURL_LOG", &curl_log)
            .env("CURL_STATUS", &curl_status)
            .env("CURL_SIZE", root.join("curl-size"))
            .env("CURL_LIMIT", root.join("curl-limit"))
            .env("CURL_TEST_NO_LIMIT", "0")
            .output()
            .unwrap();
        let _ = server.0.wait().unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(curl_status).unwrap(), "60");
        let diagnostics = fs::read_to_string(curl_log).unwrap().to_ascii_lowercase();
        assert!(diagnostics.contains("certificate"));
        assert!(String::from_utf8_lossy(&result.stderr).contains("download failed"));
        assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 0);
        assert!(make_script(
            root,
            &format!("https://{host}/app"),
            "7d641a2a7b1c449f586b444bd47a2005d83be0e142596f6d1a52da9c2256c96b",
            "hello"
        ));
        chunked_downloads(root, &proxy, &cert, &key, &tools, curl, &report);
    }

    fn chunked_downloads(
        root: &Path,
        proxy: &Path,
        cert: &Path,
        key: &Path,
        tools: &Path,
        curl: &str,
        report: &Path,
    ) {
        // Bypass cases suppress only curl's size option in the test wrapper,
        // independently exercising the script's inherited RLIMIT_FSIZE bound.
        for (posix, bypass, medium) in [
            (false, false, true),
            (true, false, true),
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
        ] {
            let (mut server, proxy_url) = start_proxy(
                proxy,
                cert,
                key,
                if medium { "medium" } else { "large" },
                report,
            );
            let prefix = root.join(format!("chunked-prefix-{posix}-{bypass}-{medium}"));
            fs::create_dir_all(prefix.join("bin")).unwrap();
            let curl_log = root.join("large-curl-stderr");
            let curl_status = root.join("large-curl-status");
            let curl_size = root.join("large-curl-size");
            let curl_limit = root.join("curl-limit");
            let mut command = Command::new("bash");
            command
                .arg(root.join("dist/hello-1.remote-sh"))
                .arg(&prefix)
                .env("https_proxy", &proxy_url)
                .env("HTTPS_PROXY", &proxy_url)
                .env("NO_PROXY", "")
                .env("no_proxy", "")
                .env("CURL_CA_BUNDLE", cert)
                .env("PATH", tool_path(tools))
                .env("REAL_CURL", curl)
                .env("CURL_LOG", &curl_log)
                .env("CURL_STATUS", &curl_status)
                .env("CURL_SIZE", &curl_size)
                .env("CURL_LIMIT", &curl_limit)
                .env("CURL_TEST_NO_LIMIT", if bypass { "1" } else { "0" });
            if posix {
                command.env("POSIXLY_CORRECT", "1");
            } else {
                command.env_remove("POSIXLY_CORRECT");
            }
            let result = command.output().unwrap();
            assert!(server.0.wait().unwrap().success());
            assert_eq!(
                fs::read_to_string(curl_limit).unwrap().trim(),
                "67108864 67108864"
            );
            if medium {
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                assert_eq!(
                    fs::metadata(prefix.join("bin/hello")).unwrap().len(),
                    33 * 1024 * 1024
                );
                assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 1);
                continue;
            }
            assert!(!result.status.success());
            let status = fs::read_to_string(curl_status).unwrap();
            assert!(
                if bypass {
                    matches!(status.as_str(), "23" | "153")
                } else {
                    matches!(status.as_str(), "63" | "23" | "153")
                },
                "unexpected curl exit: {status}"
            );
            let size: u64 = fs::read_to_string(curl_size)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let sent: u64 = fs::read_to_string(report).unwrap().parse().unwrap();
            assert!((63 * 1024 * 1024..=64 * 1024 * 1024).contains(&size));
            if bypass {
                assert_eq!(size, 64 * 1024 * 1024);
            }
            assert!(sent >= size);
            assert!(String::from_utf8_lossy(&result.stderr).contains("download failed"));
            assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 0);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod native {
    #[test]
    #[ignore = "native lane requires Linux x86-64"]
    fn remote_installer_native_tls() {
        panic!("remote installer native lane requires Linux x86-64");
    }
}
