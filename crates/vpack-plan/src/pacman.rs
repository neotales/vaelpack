use crate::{Error, PacmanMetadata, io};
use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{Read as _, Seek as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(crate) fn validate(
    name: &str,
    version: &str,
    metadata: &PacmanMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    if name.is_empty()
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+_-.".contains(&b))
    {
        return Err("invalid pacman package name".into());
    }
    if version.is_empty()
        || !version.as_bytes()[0].is_ascii_digit()
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+".contains(&b))
    {
        return Err("invalid pacman package version".into());
    }
    if !["x86_64", "aarch64"].contains(&metadata.architecture.as_str()) {
        return Err("unsupported pacman architecture".into());
    }
    let desc = &metadata.description;
    if desc.is_empty()
        || desc.trim() != desc
        || desc.contains("  ")
        || !desc.bytes().all(|b| (32..=126).contains(&b))
    {
        return Err("invalid pacman description".into());
    }
    if artifacts.is_empty() {
        return Err("pacman package requires artifacts".into());
    }
    let mut names = HashSet::new();
    for path in artifacts {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid pacman artifact filename")?;
        if name.starts_with('.')
            || name.starts_with('-')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            || !names.insert(name)
        {
            return Err("invalid or duplicate pacman artifact filename".into());
        }
    }
    Ok(())
}

// The diagnostic stream is explicitly opt-in because makepkg may print private data.
fn run_makepkg(command: &mut Command) -> Result<(), Error> {
    let diagnostic = std::env::var_os("VPACK_MAKEPKG_DIAGNOSTICS").is_some_and(|v| v == "1");
    let mut capture = if diagnostic {
        let file = tempfile::tempfile().map_err(|e| {
            io(
                "cannot capture makepkg diagnostics",
                Path::new("makepkg"),
                e,
            )
        })?;
        let stderr = file.try_clone().map_err(|e| {
            io(
                "cannot capture makepkg diagnostics",
                Path::new("makepkg"),
                e,
            )
        })?;
        let stdout = file.try_clone().map_err(|e| {
            io(
                "cannot capture makepkg diagnostics",
                Path::new("makepkg"),
                e,
            )
        })?;
        command
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        Some(file)
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
        None
    };
    let status = command.status().map_err(Error::MakepkgSpawn)?;
    if status.success() {
        return Ok(());
    }
    let diagnostics = capture.as_mut().and_then(|file| {
        file.rewind().ok()?;
        let mut bytes = Vec::new();
        file.take(65536).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    });
    Err(Error::MakepkgFailed {
        code: status.code(),
        diagnostics,
    })
}

pub(crate) fn check_makepkg() -> Result<(), Error> {
    let mut command = Command::new("makepkg");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .arg("--version");
    run_makepkg(&mut command)
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn write(
    output: &Path,
    name: &str,
    version: &str,
    metadata: &PacmanMetadata,
    artifacts: &[PathBuf],
) -> Result<(), Error> {
    validate(name, version, metadata, artifacts)?;
    let stage = tempfile::tempdir()
        .map_err(|e| io("cannot create package staging directory", output, e))?;
    let mut sources = Vec::new();
    let mut sums = Vec::new();
    let mut installs = String::new();
    for (index, artifact) in artifacts.iter().enumerate() {
        let source = format!("artifact-{index}");
        let staged = stage.path().join(&source);
        fs::copy(artifact, &staged).map_err(|e| io("cannot stage artifact", artifact, e))?;
        let checksum = vpack_checksum::hash("sha256", &staged)?;
        sources.push(quote(&source));
        sums.push(quote(&checksum));
        let filename = artifact
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid pacman artifact filename")?;
        writeln!(
            installs,
            "  install -Dm755 \"$srcdir/{source}\" \"$pkgdir/usr/bin/\"{}",
            quote(filename)
        )
        .map_err(Error::Formatting)?;
    }
    let pkgbuild = format!(
        "pkgname={}\npkgver={}\npkgrel=1\npkgdesc={}\narch=({})\nurl=''\noptions=('!strip' '!debug' 'libtool' 'staticlibs' 'docs' '!purge' '!zipman')\nsource=({})\nnoextract=({})\nsha256sums=({})\npackage() {{\n{installs}}}\n",
        quote(name),
        quote(version),
        quote(&metadata.description),
        quote(&metadata.architecture),
        sources.join(" "),
        sources.join(" "),
        sums.join(" ")
    );
    fs::write(stage.path().join("PKGBUILD"), pkgbuild)
        .map_err(|e| io("cannot write package recipe", output, e))?;
    let mut command = Command::new("makepkg");
    command
        .current_dir(stage.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", stage.path())
        .env("LC_ALL", "C")
        .env("PACKAGER", "vpack")
        .args(["--nodeps", "--noconfirm"])
        .env("CARCH", &metadata.architecture)
        .env("PKGDEST", stage.path())
        .env("SRCDEST", stage.path())
        .env("BUILDDIR", stage.path())
        .env("PKGEXT", ".pkg.tar.gz");
    run_makepkg(&mut command)?;
    let generated = stage.path().join(format!(
        "{name}-{version}-1-{}.pkg.tar.gz",
        metadata.architecture
    ));
    verify_payload(
        &generated,
        stage.path(),
        artifacts,
        name,
        version,
        &metadata.architecture,
    )?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| io("cannot create package", output, e))?;
    let mut input =
        fs::File::open(&generated).map_err(|e| io("cannot read generated package", output, e))?;
    std::io::copy(&mut input, &mut temp).map_err(|e| io("cannot write package", output, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|e| io("cannot set package permissions", output, e))?;
    }
    temp.persist(output)
        .map_err(|e| io("cannot save package", output, e.error))?;
    Ok(())
}

// The completed archive, not the recipe, is the authority: makepkg configuration
// can enable additional tidy operations, so refuse publication on any difference.
fn verify_payload(
    package: &Path,
    stage: &Path,
    artifacts: &[PathBuf],
    name: &str,
    version: &str,
    architecture: &str,
) -> Result<(), Error> {
    let file =
        fs::File::open(package).map_err(|e| io("cannot read generated package", package, e))?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut remaining: HashSet<_> = (0..artifacts.len()).collect();
    let mut seen = HashSet::new();
    for entry in archive
        .entries()
        .map_err(|e| io("cannot inspect package", package, e))?
    {
        let mut entry = entry.map_err(|e| io("cannot inspect package", package, e))?;
        // Match archive names as bytes, not Path components: Path equality normalizes
        // dot components and would accept alternate spellings of trusted paths.
        let raw = entry.path_bytes().into_owned();
        let name_bytes = raw.strip_suffix(b"/").unwrap_or(&raw);
        if !seen.insert(name_bytes.to_vec()) {
            return Err("duplicate makepkg package entry".into());
        }
        let is_directory = name_bytes == b"usr" || name_bytes == b"usr/bin";
        if is_directory {
            if !entry.header().entry_type().is_dir()
                || entry.size() != 0
                || entry
                    .header()
                    .mode()
                    .map_err(|e| io("cannot inspect package entry", package, e))?
                    != 0o755
            {
                return Err("invalid makepkg package directory".into());
            }
            continue;
        }
        if raw.as_slice() != name_bytes || !entry.header().entry_type().is_file() {
            return Err("invalid makepkg package entry".into());
        }
        if [b".BUILDINFO".as_slice(), b".MTREE"].contains(&name_bytes) {
            continue;
        }
        if name_bytes == b".PKGINFO" {
            if entry.size() > 65536 {
                return Err("invalid makepkg metadata".into());
            }
            let mut info = String::new();
            entry
                .read_to_string(&mut info)
                .map_err(|_| Error::Invalid("invalid makepkg metadata".into()))?;
            for (key, expected) in [
                ("pkgname", name.to_owned()),
                ("pkgver", format!("{version}-1")),
                ("arch", architecture.to_owned()),
            ] {
                let values: Vec<_> = info
                    .lines()
                    .filter_map(|line| line.strip_prefix(&format!("{key} = ")))
                    .collect();
                if values.as_slice() != [expected.as_str()] {
                    return Err("makepkg package metadata mismatch".into());
                }
            }
            continue;
        }
        let mut matched = false;
        for (index, artifact) in artifacts.iter().enumerate() {
            let name = artifact
                .file_name()
                .ok_or("invalid pacman artifact filename")?;
            let name = name.to_str().ok_or("invalid pacman artifact filename")?;
            if name_bytes != format!("usr/bin/{name}").as_bytes() {
                continue;
            }
            matched = true;
            if !remaining.remove(&index)
                || !entry.header().entry_type().is_file()
                || entry
                    .header()
                    .mode()
                    .map_err(|e| io("cannot inspect package entry", package, e))?
                    != 0o755
            {
                return Err("makepkg changed an executable artifact".into());
            }
            verify_artifact(&mut entry, package, stage, index)?;
        }
        if !matched {
            return Err("unexpected makepkg package entry".into());
        }
    }
    for required in [
        b".PKGINFO".as_slice(),
        b".BUILDINFO",
        b".MTREE",
        b"usr",
        b"usr/bin",
    ] {
        if !seen.contains(required) {
            return Err("required makepkg package entry missing".into());
        }
    }
    if !remaining.is_empty() {
        return Err("makepkg omitted an executable artifact".into());
    }
    Ok(())
}

fn verify_artifact<R: std::io::Read>(
    entry: &mut tar::Entry<'_, R>,
    package: &Path,
    stage: &Path,
    index: usize,
) -> Result<(), Error> {
    let staged = stage.join(format!("artifact-{index}"));
    let mut expected =
        fs::File::open(&staged).map_err(|e| io("cannot read staged artifact", &staged, e))?;
    if entry.size()
        != expected
            .metadata()
            .map_err(|e| io("cannot inspect staged artifact", &staged, e))?
            .len()
    {
        return Err("makepkg changed an executable artifact".into());
    }
    let mut actual = [0u8; 16384];
    let mut original = [0u8; 16384];
    loop {
        let count = entry
            .read(&mut actual)
            .map_err(|e| io("cannot read package entry", package, e))?;
        if count == 0 {
            break;
        }
        expected
            .read_exact(&mut original[..count])
            .map_err(|e| io("cannot read staged artifact", &staged, e))?;
        if actual[..count] != original[..count] {
            return Err("makepkg changed an executable artifact".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verify_payload;
    use std::{fs, io::Write as _};

    #[test]
    fn rejects_wrong_or_ambiguous_generated_metadata() {
        for info in [
            "pkgname = demo\npkgver = 1-1\narch = x86_64\n",
            "pkgname = demo\npkgver = 1-1\narch = aarch64\n",
            "pkgname = demo\npkgver = 2-1\narch = x86_64\n",
            "pkgname = other\npkgver = 1-1\narch = x86_64\n",
            "pkgname = demo\npkgver = 1-1\narch = x86_64\narch = aarch64\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("package.gz");
            let encoder = flate2::write::GzEncoder::new(
                fs::File::create(&archive).unwrap(),
                flate2::Compression::default(),
            );
            let mut tar = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(info.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, ".PKGINFO", info.as_bytes())
                .unwrap();
            for (name, kind) in [
                (".BUILDINFO", tar::EntryType::Regular),
                (".MTREE", tar::EntryType::Regular),
                ("usr/", tar::EntryType::Directory),
                ("usr/bin/", tar::EntryType::Directory),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(kind);
                header.set_size(0);
                header.set_mode(0o755);
                header.set_cksum();
                tar.append_data(&mut header, name, &[][..]).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap().flush().unwrap();
            let valid = info == "pkgname = demo\npkgver = 1-1\narch = x86_64\n";
            assert_eq!(
                verify_payload(&archive, dir.path(), &[], "demo", "1", "x86_64").is_ok(),
                valid
            );
        }
    }
}
