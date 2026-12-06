//! Explicit standalone detached-signature CLI.
use std::{collections::HashMap, path::PathBuf, time::Duration};
use vaelpack_gpg::{Fingerprint, Pins, gpg_backend::GpgBackend, orchestrate::sign_and_publish};

pub(crate) const HELP: &str = "sign --gpg ABSOLUTE --homedir ABSOLUTE --scratch ABSOLUTE --signing-fingerprint FULL --primary-fingerprint FULL --input FILE --output FILE [--max-bytes N] [--timeout-seconds N]\n\
Linux only. Requires a trusted GPG executable, absolute trusted GPG home with pubring.kbx, scratch and output directories, path parents, filesystem, mount namespace and procfs. The caller must start and manage the GPG agent; vpack never starts it. No default keyring or automatic key retrieval is used. No key or passphrase is read by vpack. Defaults: max input 1073741824 bytes (maximum 1073741824); direct-child timeout 30 seconds (range 1-300). A timeout cannot cancel external agent activity. No output is overwritten. Concurrent input mutation can produce a mixed snapshot; the signature covers that snapshot only and does not guarantee a later artifact or publication matches. Fingerprint matching is not trust verification.";

pub(crate) fn run(
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let first = args
        .next()
        .ok_or("sign requires explicit options; see sign --help")?;
    if first == "--help" {
        if args.next().is_some() {
            return Err("sign --help takes no other options".into());
        }
        println!("{HELP}");
        return Ok(());
    }
    let mut fields = HashMap::new();
    let mut args = std::iter::once(first).chain(args);
    while let Some(key) = args.next() {
        if !matches!(
            key.as_str(),
            "--gpg"
                | "--homedir"
                | "--scratch"
                | "--signing-fingerprint"
                | "--primary-fingerprint"
                | "--input"
                | "--output"
                | "--max-bytes"
                | "--timeout-seconds"
        ) {
            return Err("unknown sign option".into());
        }
        let value = args.next().ok_or("missing sign option value")?;
        if value.is_empty() || value.starts_with("--") || fields.insert(key, value).is_some() {
            return Err("invalid or duplicate sign option".into());
        }
    }
    let get = |name: &str| {
        fields
            .get(name)
            .map(String::as_str)
            .ok_or("missing required sign option")
    };
    let gpg = PathBuf::from(get("--gpg")?);
    let home = PathBuf::from(get("--homedir")?);
    let scratch = PathBuf::from(get("--scratch")?);
    let input = PathBuf::from(get("--input")?);
    let output = PathBuf::from(get("--output")?);
    let signing = Fingerprint::parse(get("--signing-fingerprint")?)?;
    let primary = Fingerprint::parse(get("--primary-fingerprint")?)?;
    let size = fields
        .get("--max-bytes")
        .map_or(Ok(1_073_741_824_u64), |v| v.parse())?;
    let timeout = fields
        .get("--timeout-seconds")
        .map_or(Ok(30_u64), |v| v.parse())?;
    if !(1..=1_073_741_824).contains(&size) || !(1..=300).contains(&timeout) {
        return Err("sign size or timeout outside permitted range".into());
    }
    let mut backend = GpgBackend::new(
        &gpg,
        &home,
        &scratch,
        signing.clone(),
        Duration::from_secs(timeout),
    )?;
    sign_and_publish(
        &mut backend,
        &input,
        &scratch,
        &output,
        &Pins { signing, primary },
        size,
    )?;
    Ok(())
}
