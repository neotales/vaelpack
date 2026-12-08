use crate::{Error, Package, Plan, Target, io, scoop};
use std::{fs, path::Path};

// The default archive filename and top-level directory that cargo-binstall's
// crate-metadata strategy probes for on GitHub, GitLab, and Codeberg releases.
pub(crate) fn target<'a>(plan: &'a Plan, package: &'a Package) -> Result<&'a Target, Error> {
    if let Some(target) = &package.target {
        return Ok(target);
    }
    if plan.targets.len() == 1 {
        return Ok(&plan.targets[0]);
    }
    Err("cargo-binstall requires a package target when the plan has multiple targets".into())
}

pub(crate) fn triple(target: &Target) -> Result<&'static str, Error> {
    use crate::arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("i686-unknown-linux-gnu"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("x86_64-pc-windows-msvc"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("aarch64-pc-windows-msvc"),
        ("windows", Some(CanonicalArch::X86), None) => Ok("i686-pc-windows-msvc"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("x86_64-apple-darwin"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("aarch64-apple-darwin"),
        _ => Err("cargo-binstall target has no supported Rust triple".into()),
    }
}

fn crate_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && !scoop::reserved_device(value)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn bin(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !scoop::reserved_device(value)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && value != "."
        && value != ".."
}

// The archive entry gains the Windows executable suffix; cargo-binstall appends
// `binary-ext` to the Cargo binary name when it looks inside the archive.
fn archive_bin(value: &str, target: &Target) -> String {
    if target.os == "windows" && !value.to_ascii_lowercase().ends_with(".exe") {
        format!("{value}.exe")
    } else {
        value.to_owned()
    }
}

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "cargo-binstall" {
            if package.cargo_binstall.is_some() {
                return Err("cargo-binstall metadata requires cargo-binstall format".into());
            }
            continue;
        }
        let metadata = package
            .cargo_binstall
            .as_ref()
            .ok_or("cargo-binstall requires metadata")?;
        if package.deb.is_some()
            || package.rpm.is_some()
            || package.pacman.is_some()
            || package.npm.is_some()
            || package.scoop.is_some()
            || package.winget.is_some()
            || package.brew.is_some()
            || package.remote_installer.is_some()
        {
            return Err("cargo-binstall does not accept other package metadata".into());
        }
        if package.artifacts.len() != 1 {
            return Err("cargo-binstall requires exactly one artifact".into());
        }
        if !crate_name(&plan.project.name) {
            return Err("invalid cargo-binstall crate name".into());
        }
        if !version(&plan.project.version) {
            return Err("invalid cargo-binstall crate version".into());
        }
        if !bin(&metadata.bin) {
            return Err("invalid cargo-binstall binary name".into());
        }
        let target = target(plan, package)?;
        triple(target)?;
        if target.os == "windows" && metadata.bin.to_ascii_lowercase().ends_with(".exe") {
            return Err("cargo-binstall binary name must omit the .exe suffix".into());
        }
        let artifact = plan
            .artifacts
            .iter()
            .find(|artifact| artifact.id == package.artifacts[0])
            .ok_or("unknown artifact")?;
        if package.target.is_some() {
            if artifact.target.as_ref() != package.target.as_ref() {
                return Err("cargo-binstall artifact target mismatch".into());
            }
        } else if artifact.matrix || artifact.target.is_some() {
            return Err("cargo-binstall artifact target mismatch".into());
        }
    }
    Ok(())
}

pub(crate) fn write(
    output: &Path,
    plan: &Plan,
    package: &Package,
    artifact: &Path,
) -> Result<(), Error> {
    let metadata = package
        .cargo_binstall
        .as_ref()
        .ok_or("cargo-binstall requires metadata")?;
    let target = target(plan, package)?;
    let directory = format!(
        "{}-{}-v{}",
        plan.project.name,
        triple(target)?,
        plan.project.version
    );
    let entry = format!("{directory}/{}", archive_bin(&metadata.bin, target));
    let stat = fs::metadata(artifact)
        .map_err(|e| io("cannot inspect cargo-binstall artifact", artifact, e))?;
    if !stat.is_file() {
        return Err("cargo-binstall artifact must be a regular file".into());
    }
    let source = fs::File::open(artifact)
        .map_err(|e| io("cannot open cargo-binstall artifact", artifact, e))?;
    let parent = output.parent().ok_or("invalid cargo-binstall output")?;
    let temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| io("cannot create cargo-binstall archive", output, e))?;
    let file = temp
        .reopen()
        .map_err(|e| io("cannot open cargo-binstall archive", output, e))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut tar = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_metadata(&stat);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, entry, source)
        .map_err(|e| io("cannot write cargo-binstall archive", output, e))?;
    tar.into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(|e| io("cannot finish cargo-binstall archive", output, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|e| io("cannot set cargo-binstall archive permissions", output, e))?;
    }
    temp.persist(output)
        .map_err(|e| io("cannot replace cargo-binstall archive", output, e.error))?;
    Ok(())
}
