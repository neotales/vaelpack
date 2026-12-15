use crate::{Error, Package, Project, RemoteInstallerMetadata, io};
use regex::Regex;
use std::{fmt::Write as _, fs, path::Path, sync::LazyLock};
use vaelpack_archive::installer;

const TEMPLATE: &str = "{name}-{version}-{os}-{arch}{libc_suffix}.{ext}";
const FIELDS: [&str; 7] = [
    "{name}",
    "{version}",
    "{os}",
    "{arch}",
    "{libc}",
    "{libc_suffix}",
    "{ext}",
];

static BASE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\Ahttps://[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*(?::[0-9]{1,5})?(/[a-zA-Z0-9._~+/-]*)?\z",
    )
    .expect("valid installer URL pattern")
});
static TARGET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(linux-(amd64|amd32|arm64|arm32)(-(glibc|musl))?|(macos|windows)-(amd64|amd32|arm64|arm32))\z")
        .expect("valid installer target pattern")
});

// Embed small, deterministic fixtures so the standalone self-tests don't depend
// on platform-specific tar creation flags or on permissions to create links.
fn self_test_tar(extra: Option<(&str, tar::EntryType)>) -> std::io::Result<Vec<u8>> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gzip);
    let mut sample = tar::Header::new_ustar();
    sample.set_mode(0o644);
    sample.set_size(5);
    tar.append_data(&mut sample, "sample", &b"hello"[..])?;
    if let Some((name, kind)) = extra {
        let mut header = tar::Header::new_ustar();
        // Bypass the writer's safe-path checks for these inert test entries.
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_size(0);
        if kind.is_symlink() || kind.is_hard_link() {
            header.set_link_name("sample")?;
        }
        header.set_cksum();
        tar.append(&header, std::io::empty())?;
    }
    tar.into_inner()?.finish()
}

fn self_test_zip(entries: &[&str]) -> std::io::Result<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    // Unix symlink mode (0o120777 << 16 in external attributes), matching
    // bsdtar/libarchive link detection.
    let link_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o777);
    for entry in entries {
        if *entry == "link" {
            // add_symlink ORs S_IFLNK into the permissions, producing
            // external attributes of 0o120777 << 16.
            writer.add_symlink(*entry, "sample", link_options)?;
        } else {
            writer.start_file(*entry, options)?;
            let data: &[u8] = if *entry == "sample" { b"hello" } else { b"x" };
            std::io::Write::write_all(&mut writer, data)?;
        }
    }
    Ok(writer.finish()?.into_inner())
}

pub(crate) fn is_release(package: &Package) -> bool {
    package
        .remote_installer
        .as_ref()
        .is_some_and(|m| m.base_url.is_some())
}

pub(crate) fn base_url(value: &str) -> bool {
    value.len() <= 2048
        && BASE_URL.is_match(value)
        && !value.split('/').any(|part| matches!(part, "." | ".."))
        && !value
            .strip_prefix("https://")
            .and_then(|v| v.split('/').next())
            .and_then(|v| v.split_once(':'))
            .is_some_and(|(_, port)| port.parse::<u16>().map_or(true, |p| p == 0))
}

fn asset_name(value: &str) -> bool {
    value.len() <= 240
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        && !value.ends_with('.')
}

pub(crate) fn binary_name(value: &str) -> bool {
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    asset_name(value)
        && !value.contains('+')
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

pub(crate) fn app_prefix(meta: &RemoteInstallerMetadata, project: &str) -> Result<String, Error> {
    let Some(prefix) = &meta.env_prefix else {
        return Ok(installer::env_prefix(project));
    };
    if !prefix
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_uppercase() || *b == b'_')
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("invalid remote installer environment prefix".into());
    }
    Ok(prefix.clone())
}

pub(crate) fn bin_name<'a>(meta: &'a RemoteInstallerMetadata, project: &'a str) -> &'a str {
    meta.bin_name.as_deref().unwrap_or_else(|| {
        if meta.name.is_empty() {
            project
        } else {
            &meta.name
        }
    })
}

pub(crate) struct Release<'a> {
    settings: [(&'static str, &'a str); 9],
    env_prefix: String,
    targets: String,
}

impl<'a> Release<'a> {
    pub(crate) fn new(
        project: &'a Project,
        meta: &'a RemoteInstallerMetadata,
    ) -> Result<Self, Error> {
        let base = meta
            .base_url
            .as_deref()
            .filter(|url| base_url(url))
            .ok_or("invalid release installer HTTPS base URL")?;
        if !meta.url.is_empty() || !meta.sha256.is_empty() {
            return Err("release installer base_url cannot be combined with url or sha256".into());
        }
        let bin = bin_name(meta, &project.name);
        let name = if meta.name.is_empty() {
            bin
        } else {
            &meta.name
        };
        let version = meta.version.as_deref().unwrap_or(&project.version);
        let latest = meta.latest_file.as_deref().unwrap_or("latest.txt");
        let checksums = meta.checksums_file.as_deref().unwrap_or("SHA256SUMS.txt");
        let libc = meta.linux_libc.as_deref().unwrap_or("glibc");
        let pattern = meta.archive_template.as_deref().unwrap_or(TEMPLATE);
        if !binary_name(bin) || ![name, latest, checksums].into_iter().all(asset_name) {
            return Err("invalid release installer filename".into());
        }
        if !asset_name(version.strip_prefix('v').unwrap_or(version))
            || !matches!(libc, "glibc" | "musl" | "")
            || !meta.targets.iter().all(|t| TARGET.is_match(t))
        {
            return Err("invalid release installer version, libc, or target".into());
        }
        let sample = FIELDS
            .iter()
            .fold(pattern.to_owned(), |s, field| s.replace(field, "x"));
        if !asset_name(&sample) {
            return Err("invalid release installer archive template".into());
        }
        Ok(Self {
            settings: [
                ("ReleaseBase", base.trim_end_matches('/')),
                ("ReleaseVersion", version),
                ("LatestFile", latest),
                ("ChecksumsFile", checksums),
                ("ArchiveTemplate", pattern),
                ("ReleaseName", name),
                ("ArchiveBin", bin),
                ("AutoExe", if meta.bin_name.is_none() { "1" } else { "0" }),
                ("LinuxLibc", libc),
            ],
            env_prefix: app_prefix(meta, &project.name)?,
            targets: meta.targets.join(" "),
        })
    }

    pub(crate) fn write(&self, output: &Path, format: &str) -> Result<(), Error> {
        let mut settings = self.settings.to_vec();
        settings.push((
            if format == "remote-sh" { "app" } else { "App" },
            &self.env_prefix,
        ));
        settings.push(("ReleaseTargets", &self.targets));
        let mut fixtures = Vec::new();
        for (key, entry) in [
            ("TestTarGood", None),
            (
                "TestTarTraversal",
                Some(("../escape", tar::EntryType::Regular)),
            ),
            ("TestTarAbsolute", Some(("/abs", tar::EntryType::Regular))),
            ("TestTarLink", Some(("link", tar::EntryType::Symlink))),
            ("TestTarHardlink", Some(("hard", tar::EntryType::Link))),
        ] {
            let bytes = self_test_tar(entry)
                .map_err(|e| io("cannot create installer self-test fixture", output, e))?;
            let mut encoded = String::new();
            for byte in bytes {
                if format == "remote-sh" {
                    let _ = write!(encoded, "\\0{byte:03o}");
                } else {
                    let _ = write!(encoded, "{byte:02x}");
                }
            }
            fixtures.push((key, encoded));
        }
        for (key, entries) in [
            ("TestZipGood", &["sample"][..]),
            ("TestZipTraversal", &["sample", "../escape"][..]),
            ("TestZipAbsolute", &["sample", "/abs"][..]),
            ("TestZipLink", &["sample", "link"][..]),
        ] {
            let bytes = self_test_zip(entries)
                .map_err(|e| io("cannot create installer self-test fixture", output, e))?;
            let mut encoded = String::new();
            for byte in bytes {
                if format == "remote-sh" {
                    let _ = write!(encoded, "\\0{byte:03o}");
                } else {
                    let _ = write!(encoded, "{byte:02x}");
                }
            }
            fixtures.push((key, encoded));
        }
        settings.extend(fixtures.iter().map(|(key, value)| (*key, value.as_str())));
        let script = if format == "remote-sh" {
            installer::bash(&settings, include_str!("installer/release.sh"))
        } else {
            let body = concat!(
                include_str!("installer/download.ps1"),
                include_str!("installer/release.ps1"),
            );
            installer::powershell(
                &settings,
                include_str!("installer/release_parameters.ps1").trim_end(),
                body,
            )
        };
        fs::write(output, script).map_err(|e| io("cannot write release installer", output, e))
    }
}
