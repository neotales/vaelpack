//! Normalized architecture identifiers, ecosystem presets, and per-arch overrides.
//!
//! Vaelpack normalizes incoming target architectures (such as `x86_64`, `x64`,
//! `aarch64`, `386`, `i686`, `armv7`) into canonical names (`amd64`, `arm64`,
//! `x86`, `arm`, `riscv64`, `ppc64le`, `s390x`, `loong64`).
//!
//! Users can emit filenames and template `.Arch` values using:
//! - Vaelpack's normalized default (`"vael"`: `amd64`, `arm64`, `x86`, `arm`, ...),
//! - an ecosystem preset (`"go"`, `"rust"`, `"dotnet"`, `"node"`, `"debian"`,
//!   `"rpm"`, `"pacman"`, `"winget"`, `"scoop"`), and/or
//! - explicit per-architecture `arch_overrides` (`archOverrides` in `vpack.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Error;

/// Canonical normalized CPU architecture used internally across Vaelpack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CanonicalArch {
    /// 64-bit x86 (`amd64`, `x86_64`, `x64`).
    Amd64,
    /// 64-bit ARM (`arm64`, `aarch64`).
    Arm64,
    /// 32-bit x86 (`x86`, `386`, `i386`, `i686`, `ia32`, `32bit`).
    X86,
    /// 32-bit ARM (`arm`, `armv7`, `armv7l`, `armv7hl`, `armhf`, `armel`).
    Arm,
    /// 64-bit RISC-V (`riscv64`, `riscv64gc`).
    Riscv64,
    /// 64-bit little-endian PowerPC (`ppc64le`, `powerpc64le`, `ppc64el`).
    Ppc64le,
    /// IBM Z / System z (`s390x`).
    S390x,
    /// 64-bit `LoongArch` (`loong64`, `loongarch64`).
    Loong64,
}

impl CanonicalArch {
    /// Parses a canonical architecture name or common ecosystem alias (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "amd64" | "x86_64" | "x64" | "x86-64" | "64bit" => Some(Self::Amd64),
            "arm64" | "aarch64" => Some(Self::Arm64),
            "x86" | "386" | "i386" | "i686" | "ia32" | "32bit" | "amd32" => Some(Self::X86),
            "arm" | "armv7" | "armv7l" | "armv7hl" | "armhf" | "armel" | "arm32" => Some(Self::Arm),
            "riscv64" | "riscv64gc" => Some(Self::Riscv64),
            "ppc64le" | "powerpc64le" | "ppc64el" | "ppc64" => Some(Self::Ppc64le),
            "s390x" => Some(Self::S390x),
            "loong64" | "loongarch64" => Some(Self::Loong64),
            _ => None,
        }
    }

    /// Returns the host CPU architecture normalized into [`CanonicalArch`] if recognized.
    #[must_use]
    pub fn host() -> Option<Self> {
        Self::parse(std::env::consts::ARCH)
    }

    /// Returns Vaelpack's canonical normalized architecture name (`amd64`, `arm64`, `x86`, ...).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Amd64 => "amd64",
            Self::Arm64 => "arm64",
            Self::X86 => "x86",
            Self::Arm => "arm",
            Self::Riscv64 => "riscv64",
            Self::Ppc64le => "ppc64le",
            Self::S390x => "s390x",
            Self::Loong64 => "loong64",
        }
    }

    /// Returns the architecture label used by the given [`ArchPreset`].
    #[must_use]
    pub const fn format(self, preset: ArchPreset) -> &'static str {
        match preset {
            ArchPreset::Vael => self.as_str(),
            ArchPreset::Go => match self {
                Self::Amd64 => "amd64",
                Self::Arm64 => "arm64",
                Self::X86 => "386",
                Self::Arm => "arm",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64le",
                Self::S390x => "s390x",
                Self::Loong64 => "loong64",
            },
            ArchPreset::Rust => match self {
                Self::Amd64 => "x86_64",
                Self::Arm64 => "aarch64",
                Self::X86 => "i686",
                Self::Arm => "armv7",
                Self::Riscv64 => "riscv64gc",
                Self::Ppc64le => "powerpc64le",
                Self::S390x => "s390x",
                Self::Loong64 => "loongarch64",
            },
            ArchPreset::Dotnet | ArchPreset::Winget => match self {
                Self::Amd64 => "x64",
                Self::Arm64 => "arm64",
                Self::X86 => "x86",
                Self::Arm => "arm",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64le",
                Self::S390x => "s390x",
                Self::Loong64 => "loongarch64",
            },
            ArchPreset::Node => match self {
                Self::Amd64 => "x64",
                Self::Arm64 => "arm64",
                Self::X86 => "ia32",
                Self::Arm => "arm",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64",
                Self::S390x => "s390x",
                Self::Loong64 => "loong64",
            },
            ArchPreset::Debian => match self {
                Self::Amd64 => "amd64",
                Self::Arm64 => "arm64",
                Self::X86 => "i386",
                Self::Arm => "armhf",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64el",
                Self::S390x => "s390x",
                Self::Loong64 => "loong64",
            },
            ArchPreset::Rpm | ArchPreset::Pacman => match self {
                Self::Amd64 => "x86_64",
                Self::Arm64 => "aarch64",
                Self::X86 => "i686",
                Self::Arm => "armv7hl",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64le",
                Self::S390x => "s390x",
                Self::Loong64 => "loongarch64",
            },
            ArchPreset::Scoop => match self {
                Self::Amd64 => "64bit",
                Self::Arm64 => "arm64",
                Self::X86 => "32bit",
                Self::Arm => "arm",
                Self::Riscv64 => "riscv64",
                Self::Ppc64le => "ppc64le",
                Self::S390x => "s390x",
                Self::Loong64 => "loong64",
            },
        }
    }
}

/// Ecosystem architecture naming preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchPreset {
    /// Vaelpack normalized default: `amd64`, `arm64`, `x86`, `arm`, `riscv64`, `ppc64le`, `s390x`, `loong64`.
    #[default]
    #[serde(alias = "default", alias = "vaelpack")]
    Vael,
    /// Go (`GOARCH`) naming: `amd64`, `arm64`, `386`, `arm`, ...
    #[serde(alias = "golang")]
    Go,
    /// Rust (`std::env::consts::ARCH`) naming: `x86_64`, `aarch64`, `i686`, `armv7`, ...
    #[serde(alias = "cargo")]
    Rust,
    /// .NET RID naming: `x64`, `arm64`, `x86`, `arm`, ...
    #[serde(alias = "rid")]
    Dotnet,
    /// Node.js (`process.arch`) / npm naming: `x64`, `arm64`, `ia32`, `arm`, ...
    #[serde(alias = "nodejs", alias = "npm")]
    Node,
    /// Debian (`dpkg`) naming: `amd64`, `arm64`, `i386`, `armhf`, `ppc64el`, ...
    #[serde(alias = "deb")]
    Debian,
    /// RPM naming: `x86_64`, `aarch64`, `i686`, `armv7hl`, ...
    Rpm,
    /// Arch Linux `pacman` naming: `x86_64`, `aarch64`, `i686`, ...
    Pacman,
    /// `WinGet` naming: `x64`, `arm64`, `x86`, `arm`, ...
    Winget,
    /// Scoop naming: `64bit`, `arm64`, `32bit`, ...
    Scoop,
}

/// Normalizes an input architecture string into Vaelpack's canonical form when recognized,
/// leaving unrecognized custom strings intact.
#[must_use]
pub fn normalize_arch(raw: &str) -> String {
    CanonicalArch::parse(raw).map_or_else(|| raw.to_owned(), |arch| arch.as_str().to_owned())
}

/// Normalizes a target key string like `"linux-x86_64"` -> `"linux-amd64"`.
#[must_use]
pub fn normalize_target_key(key: &str) -> String {
    let Some((os, rest)) = key.split_once('-') else {
        return key.to_owned();
    };
    if let Some((arch, abi)) = rest.split_once('-') {
        format!("{os}-{}-{abi}", normalize_arch(arch))
    } else {
        format!("{os}-{}", normalize_arch(rest))
    }
}

/// Resolves the display/output architecture string for `raw_arch` using an optional
/// [`ArchPreset`] (defaults to [`ArchPreset::Vael`]) and explicit per-arch overrides.
#[must_use]
pub fn resolve_display_arch(
    raw_arch: &str,
    preset: Option<ArchPreset>,
    overrides: &BTreeMap<String, String>,
) -> String {
    if let Some(exact) = overrides.get(raw_arch) {
        return exact.clone();
    }
    if let Some(canonical) = CanonicalArch::parse(raw_arch) {
        if let Some(val) = overrides.get(canonical.as_str()) {
            return val.clone();
        }
        for (k, v) in overrides {
            if CanonicalArch::parse(k) == Some(canonical) {
                return v.clone();
            }
        }
        return canonical.format(preset.unwrap_or_default()).to_owned();
    }
    raw_arch.to_owned()
}

/// Validates user-supplied `arch_overrides` values so they are safe filename segments.
///
/// # Errors
/// Returns an error if any override value is empty or contains path separators / control chars.
pub fn validate_overrides(overrides: &BTreeMap<String, String>) -> Result<(), Error> {
    for (k, v) in overrides {
        if k.trim().is_empty() || v.trim().is_empty() {
            return Err("arch_overrides keys and values must be non-empty".into());
        }
        if v.contains('/')
            || v.contains('\\')
            || v == "."
            || v == ".."
            || v.contains("..")
            || !v
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(Error::Invalid(format!(
                "invalid arch_overrides value `{v}`: must be a safe filename token"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_arch_aliases() {
        assert_eq!(normalize_arch("x86_64"), "amd64");
        assert_eq!(normalize_arch("x64"), "amd64");
        assert_eq!(normalize_arch("amd64"), "amd64");
        assert_eq!(normalize_arch("aarch64"), "arm64");
        assert_eq!(normalize_arch("arm64"), "arm64");
        assert_eq!(normalize_arch("386"), "x86");
        assert_eq!(normalize_arch("i686"), "x86");
        assert_eq!(normalize_arch("x86"), "x86");
        assert_eq!(normalize_arch("armv7"), "arm");
        assert_eq!(normalize_arch("riscv64gc"), "riscv64");
    }

    #[test]
    fn resolves_presets_and_overrides() {
        let empty = BTreeMap::new();
        assert_eq!(resolve_display_arch("x86_64", None, &empty), "amd64");
        assert_eq!(
            resolve_display_arch("amd64", Some(ArchPreset::Rust), &empty),
            "x86_64"
        );
        assert_eq!(
            resolve_display_arch("arm64", Some(ArchPreset::Rust), &empty),
            "aarch64"
        );
        assert_eq!(
            resolve_display_arch("amd64", Some(ArchPreset::Dotnet), &empty),
            "x64"
        );
        assert_eq!(
            resolve_display_arch("x86", Some(ArchPreset::Go), &empty),
            "386"
        );
        assert_eq!(
            resolve_display_arch("x86", Some(ArchPreset::Node), &empty),
            "ia32"
        );
        assert_eq!(
            resolve_display_arch("amd64", Some(ArchPreset::Scoop), &empty),
            "64bit"
        );

        let mut overrides = BTreeMap::new();
        overrides.insert("x86_64".into(), "x64-v3".into());
        assert_eq!(
            resolve_display_arch("amd64", Some(ArchPreset::Go), &overrides),
            "x64-v3"
        );
    }
}
