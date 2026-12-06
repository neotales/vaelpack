use crate::{Error, NpmMetadata, io};
use std::{fs, path::Path};

pub(crate) fn validate_file(artifact: &Path) -> Result<(), Error> {
    let stat =
        fs::metadata(artifact).map_err(|e| io("cannot inspect npm artifact", artifact, e))?;
    if !stat.is_file() {
        return Err("npm artifact must be a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if stat.permissions().mode() & 0o111 == 0 {
            return Err("npm artifact must be executable".into());
        }
    }
    Ok(())
}

pub(crate) fn validate(name: &str, version: &str, metadata: &NpmMetadata) -> Result<(), Error> {
    fn safe_name(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= 100
            && value.as_bytes()[0].is_ascii_lowercase()
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    }
    if !safe_name(name) || !safe_name(&metadata.bin) {
        return Err("invalid npm name or bin command".into());
    }
    let parts: Vec<_> = version.split('.').collect();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || (p.len() > 1 && p.starts_with('0'))
                || !p.bytes().all(|b| b.is_ascii_digit())
                || p.len() > 9
        })
    {
        return Err("npm version must be a numeric major.minor.patch".into());
    }
    if metadata.os != "linux" || !matches!(metadata.cpu.as_str(), "x64" | "arm64") {
        return Err("unsupported npm executable platform".into());
    }
    if !cfg!(unix) {
        return Err("npm executable packaging requires Unix".into());
    }
    Ok(())
}

pub(crate) fn write(
    output: &Path,
    name: &str,
    version: &str,
    metadata: &NpmMetadata,
    artifact: &Path,
) -> Result<(), Error> {
    validate_file(artifact)?;
    let source =
        fs::File::open(artifact).map_err(|e| io("cannot open npm artifact", artifact, e))?;
    let stat = source
        .metadata()
        .map_err(|e| io("cannot inspect npm artifact", artifact, e))?;
    if !stat.is_file() {
        return Err("npm artifact must be a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if stat.permissions().mode() & 0o111 == 0 {
            return Err("npm artifact must be executable".into());
        }
    }
    let parent = output.parent().ok_or("invalid npm output")?;
    let tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| io("cannot create npm archive", output, e))?;
    let file = tmp
        .reopen()
        .map_err(|e| io("cannot open npm archive", output, e))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut tar = tar::Builder::new(encoder);
    let json = serde_json::json!({"name":name,"version":version,"bin":{&metadata.bin:format!("bin/{}", metadata.bin)},"os":[metadata.os],"cpu":[metadata.cpu]}).to_string();
    let mut header = tar::Header::new_gnu();
    header.set_size(json.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "package/package.json", json.as_bytes())
        .map_err(|e| io("cannot write npm metadata", output, e))?;
    let mut header = tar::Header::new_gnu();
    header.set_metadata(&stat);
    header.set_cksum();
    tar.append_data(&mut header, format!("package/bin/{}", metadata.bin), source)
        .map_err(|e| io("cannot write npm executable", output, e))?;
    tar.into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(|e| io("cannot finish npm archive", output, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|e| io("cannot set npm archive permissions", output, e))?;
    }
    tmp.persist(output)
        .map_err(|e| io("cannot replace npm archive", output, e.error))?;
    Ok(())
}
