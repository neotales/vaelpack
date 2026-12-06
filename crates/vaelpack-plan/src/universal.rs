//! Pure-Rust macOS Mach-O universal (fat) binary assembler (no `lipo` or `unsafe` required).

use crate::Error;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

const FAT_MAGIC: u32 = 0xCAFE_BABE;
const MH_MAGIC: u32 = 0xFEED_FACE;
const MH_CIGAM: u32 = 0xCEFA_EDFE;
const MH_MAGIC_64: u32 = 0xFEED_FACF;
const MH_CIGAM_64: u32 = 0xCFFA_EDFE;
const PAGE_ALIGN_SHIFT: u32 = 14; // 16 KiB (required for Apple Silicon / arm64)
const PAGE_ALIGN_BYTES: usize = 1 << PAGE_ALIGN_SHIFT;

/// Configuration for assembling a macOS universal Mach-O binary from multiple single-arch binaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniversalBinaryConfig {
    /// Identifier of this universal artifact.
    pub id: String,
    /// Optional Go template override for output naming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_template: Option<String>,
    /// Source artifact IDs (e.g. `macos-x86_64` and `macos-aarch64` binaries).
    pub artifacts: Vec<String>,
    /// Output path for the assembled fat binary.
    pub output: PathBuf,
}

struct MachoSlice {
    cputype: u32,
    cpusubtype: u32,
    bytes: Vec<u8>,
}

fn parse_macho_header(bytes: &[u8], path: &Path) -> Result<(u32, u32), Error> {
    if bytes.len() < 12 {
        return Err(Error::Invalid(format!(
            "input {} is too small to be a Mach-O binary",
            path.display()
        )));
    }
    let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let (cputype, cpusubtype) = match magic {
        MH_MAGIC | MH_MAGIC_64 => (
            u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        ),
        MH_CIGAM | MH_CIGAM_64 => (
            u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        ),
        _ => {
            return Err(Error::Invalid(format!(
                "input {} is not a thin Mach-O executable (magic 0x{magic:08x})",
                path.display()
            )));
        }
    };
    Ok((cputype, cpusubtype))
}

/// Assembles thin Mach-O executables into a single macOS universal (`FAT_MAGIC`) binary.
///
/// Works on any host OS (Linux, macOS, Windows) without requiring Xcode's `lipo`.
///
/// # Errors
/// Returns an error if fewer than 2 inputs are given, any input is not a valid thin Mach-O
/// executable, architectures collide, or output size exceeds 32-bit Mach-O fat limits.
pub fn assemble(inputs: &[PathBuf], output: &Path) -> Result<(), Error> {
    if inputs.len() < 2 {
        return Err("universal binary requires at least two input Mach-O binaries".into());
    }
    let mut slices = Vec::with_capacity(inputs.len());
    let mut seen_cpus = HashSet::new();
    for path in inputs {
        let bytes = fs::read(path).map_err(|e| {
            Error::Invalid(format!("cannot read Mach-O input {}: {e}", path.display()))
        })?;
        let (cputype, cpusubtype) = parse_macho_header(&bytes, path)?;
        if !seen_cpus.insert((cputype, cpusubtype)) {
            return Err(format!(
                "duplicate Mach-O architecture (cputype=0x{cputype:x}, cpusubtype=0x{cpusubtype:x})"
            )
            .into());
        }
        slices.push(MachoSlice {
            cputype,
            cpusubtype,
            bytes,
        });
    }

    let nfat = u32::try_from(slices.len())
        .map_err(|_| Error::Invalid("too many universal binary slices".into()))?;
    let header_len = 8 + slices.len() * 20;
    let mut offset = align_up(header_len, PAGE_ALIGN_BYTES);
    let mut arch_entries = Vec::with_capacity(slices.len());
    for slice in &slices {
        let off32 = u32::try_from(offset)
            .map_err(|_| Error::Invalid("universal binary exceeds 4 GiB FAT32 limit".into()))?;
        let size32 = u32::try_from(slice.bytes.len())
            .map_err(|_| Error::Invalid("Mach-O slice exceeds 4 GiB FAT32 limit".into()))?;
        arch_entries.push((slice.cputype, slice.cpusubtype, off32, size32));
        offset = align_up(offset + slice.bytes.len(), PAGE_ALIGN_BYTES);
    }

    let mut fat = Vec::with_capacity(offset);
    fat.extend_from_slice(&FAT_MAGIC.to_be_bytes());
    fat.extend_from_slice(&nfat.to_be_bytes());
    for (cputype, cpusubtype, off32, size32) in &arch_entries {
        fat.extend_from_slice(&cputype.to_be_bytes());
        fat.extend_from_slice(&cpusubtype.to_be_bytes());
        fat.extend_from_slice(&off32.to_be_bytes());
        fat.extend_from_slice(&size32.to_be_bytes());
        fat.extend_from_slice(&PAGE_ALIGN_SHIFT.to_be_bytes());
    }
    for (slice, (_, _, off32, _)) in slices.iter().zip(arch_entries.iter()) {
        let target_offset = *off32 as usize;
        if fat.len() < target_offset {
            fat.resize(target_offset, 0);
        }
        fat.extend_from_slice(&slice.bytes);
    }

    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| Error::Invalid(format!("cannot create universal output dir: {e}")))?;
    }
    fs::write(output, &fat)
        .map_err(|e| Error::Invalid(format!("cannot write universal binary: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(output, fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

const fn align_up(value: usize, align: usize) -> usize {
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value + (align - rem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_macho_64_le(cputype: u32, cpusubtype: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MH_CIGAM_64.to_be_bytes()); // little-endian MH_MAGIC_64
        out.extend_from_slice(&cputype.to_le_bytes());
        out.extend_from_slice(&cpusubtype.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn assembles_x86_64_and_arm64_universal_binary() {
        let dir = tempfile::tempdir().unwrap();
        let x64 = dir.path().join("app-x86_64");
        let arm64 = dir.path().join("app-arm64");
        let out = dir.path().join("app-universal");

        // CPU_TYPE_X86_64 = 0x01000007, CPU_TYPE_ARM64 = 0x0100000C
        let x64_bytes = fake_macho_64_le(0x0100_0007, 3, b"x64-body");
        let arm64_bytes = fake_macho_64_le(0x0100_000C, 0, b"arm64-body");
        fs::write(&x64, &x64_bytes).unwrap();
        fs::write(&arm64, &arm64_bytes).unwrap();

        assemble(&[x64, arm64], &out).unwrap();
        let fat = fs::read(&out).unwrap();
        assert_eq!(&fat[0..4], &FAT_MAGIC.to_be_bytes());
        assert_eq!(u32::from_be_bytes([fat[4], fat[5], fat[6], fat[7]]), 2);
        // First slice sits at 16 KiB boundary.
        assert_eq!(
            &fat[PAGE_ALIGN_BYTES..PAGE_ALIGN_BYTES + x64_bytes.len()],
            x64_bytes.as_slice()
        );
        // Second slice sits at 32 KiB boundary.
        assert_eq!(
            &fat[PAGE_ALIGN_BYTES * 2..PAGE_ALIGN_BYTES * 2 + arm64_bytes.len()],
            arm64_bytes.as_slice()
        );
    }
}
