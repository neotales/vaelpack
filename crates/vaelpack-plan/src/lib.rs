//! Release configuration, planning and local orchestration.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    io::{Read as _, Seek as _},
    path::{Path, PathBuf},
};

pub mod arch;
mod binstall;
mod brew;
pub mod changelog;
pub mod choco;
pub mod docker;
pub(crate) mod exec;
pub mod flatpak;
pub mod js_config;
pub mod macos_pkg;
pub mod msi;
pub mod msix;
mod npm;
mod nuget;
mod pacman;
pub mod ports;
pub mod pro;
mod release_installer;
mod remote_installer;
pub mod remote_ps1;
pub mod ruby;
pub mod sbom;
mod scoop;
pub mod template;
pub mod universal;
mod winget;

pub use arch::{ArchPreset, CanonicalArch};
pub use js_config::LoadOptions;
/// Errors produced while loading, planning or executing a release.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A filesystem operation failed.
    #[error("{operation}: {}", path.display())]
    Io {
        /// Operation attempted.
        operation: &'static str,
        /// Safe filename for display.
        name: String,
        /// Original path for programmatic inspection.
        path: PathBuf,
        /// Original I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Invalid or unsupported configuration or request.
    #[error("{0}")]
    Invalid(String),
    /// A requested package format is unsupported.
    #[error("format {0} is not implemented")]
    UnsupportedFormat(String),
    /// A successful build did not produce the required file.
    #[error("builder {tool} did not produce artifact: {}", path.display())]
    MissingOutput {
        /// Builder name.
        tool: String,
        /// Filename safe for display.
        name: String,
        /// Expected path.
        path: PathBuf,
        /// Filesystem cause.
        #[source]
        source: std::io::Error,
    },
    /// Invalid TOML input.
    #[error("invalid TOML")]
    Toml(#[source] toml::de::Error),
    /// Invalid YAML input.
    #[error("invalid YAML")]
    Yaml(#[source] serde_yaml::Error),
    /// Invalid or unrepresentable plan JSON.
    #[error("invalid config or plan: {0}")]
    Json(#[source] serde_json::Error),
    /// Formatting the checksum output failed.
    #[error("cannot format checksums")]
    Formatting(#[source] std::fmt::Error),
    /// Failed process execution.
    #[error("cannot execute builder")]
    Process(#[source] neotales_exec::Error),
    /// A Cargo matrix build exited unsuccessfully.
    #[error("builder cargo failed{diagnostics}")]
    CargoBuild {
        /// Compiler error summaries, without source excerpts or paths from diagnostic spans.
        diagnostics: String,
        /// Cargo's unsuccessful process exit status.
        #[source]
        source: CargoBuildFailure,
    },
    /// The makepkg executable could not be started.
    #[error("cannot execute makepkg")]
    MakepkgSpawn(#[source] std::io::Error),
    /// makepkg terminated unsuccessfully; its error excludes potentially sensitive output.
    #[error(
        "makepkg failed with exit code {code:?}; set VPACK_MAKEPKG_DIAGNOSTICS=1 to show potentially sensitive tool output"
    )]
    MakepkgFailed {
        /// Exit code, or none if the process was terminated by a signal.
        code: Option<i32>,
        /// Captured output only when explicitly enabled; it can contain sensitive information.
        diagnostics: Option<Vec<u8>>,
    },
    /// The uv executable could not be started.
    #[error("cannot execute uv builder")]
    UvSpawn(#[source] std::io::Error),
    /// uv terminated unsuccessfully; its output is excluded from the display.
    #[error(
        "uv builder failed with {status}; reproduce in the CLI with VPACK_UV_DIAGNOSTICS=1 to show potentially sensitive tool output"
    )]
    UvFailed {
        /// Process exit status, including signal termination.
        status: std::process::ExitStatus,
        /// Captured output only when explicitly enabled.
        diagnostics: Option<Vec<u8>>,
        /// Whether capture was truncated or could not be completed.
        capture_incomplete: bool,
    },
    /// Cargo metadata could not be executed.
    #[error("cannot execute cargo metadata")]
    MetadataProcess(#[source] neotales_exec::Error),
    /// Cargo metadata exited unsuccessfully.
    #[error("cargo metadata failed")]
    MetadataStatus(#[source] std::io::Error),
    /// Cargo metadata could not be decoded.
    #[error("invalid cargo metadata")]
    MetadataJson(#[source] serde_json::Error),
    /// Archive operation failed.
    #[error(transparent)]
    Archive(#[from] vaelpack_archive::Error),
    /// The script hook failed.
    #[error(transparent)]
    Script(#[from] vaelpack_script::Error),
    /// Checksum operation failed.
    #[error(transparent)]
    Checksum(#[from] vaelpack_checksum::Error),
}

/// An unsuccessful Cargo build process.
#[derive(Debug, thiserror::Error)]
#[error("cargo exited with {status}")]
pub struct CargoBuildFailure {
    /// Cargo's exit status, including termination by signal where applicable.
    pub status: std::process::ExitStatus,
}

impl Error {
    /// Returns up to 64 KiB of sensitive makepkg output only when explicitly opted in.
    /// Callers decide whether and where to display it; `Display` never includes it.
    #[must_use]
    pub fn makepkg_diagnostics(&self) -> Option<&[u8]> {
        match self {
            Self::MakepkgFailed { diagnostics, .. } => diagnostics.as_deref(),
            _ => None,
        }
    }
    /// Returns up to 64 KiB combined from uv output streams when opted in.
    /// Stream interleaving is unspecified; output can contain sensitive data.
    /// The caller chooses whether to display it; `Display` never includes it.
    #[must_use]
    pub fn uv_diagnostics(&self) -> Option<&[u8]> {
        match self {
            Self::UvFailed { diagnostics, .. } => diagnostics.as_deref(),
            _ => None,
        }
    }
    /// Indicates that explicitly enabled uv diagnostics are incomplete.
    #[must_use]
    pub fn uv_diagnostics_incomplete(&self) -> bool {
        matches!(
            self,
            Self::UvFailed {
                capture_incomplete: true,
                ..
            }
        )
    }
}
impl From<String> for Error {
    fn from(value: String) -> Self {
        Self::Invalid(value)
    }
}
impl From<&str> for Error {
    fn from(value: &str) -> Self {
        Self::Invalid(value.into())
    }
}
fn safe_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "<directory>".into(),
        |v| v.to_string_lossy().into_owned(),
    )
}
fn io(operation: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        operation,
        name: safe_name(path),
        path: path.to_owned(),
        source,
    }
}

/// The formats recognized by this release tool and their implementation state.
pub const FORMATS: &[(&str, bool)] = &[
    ("tar", true),
    ("tar.gz", true),
    ("tar.xz", true),
    ("tar.zst", true),
    ("zip", true),
    ("binary", true),
    ("install.sh", true),
    ("install.ps1", true),
    ("remote-sh", true),
    ("remote-ps1", true),
    ("deb", true),
    ("rpm", true),
    ("pacman", true),
    ("flatpak", true),
    ("winget", true),
    ("scoop", true),
    ("choco", true),
    ("chocolatey", true),
    ("brew", true),
    ("ports", true),
    ("wix", true),
    ("msi", true),
    ("msix", true),
    ("appx", true),
    ("npm", true),
    ("macos-pkg", true),
    ("nuget", true),
    ("cargo-binstall", true),
    ("docker", true),
    ("oci", true),
    ("custom", true),
];

/// A release project.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Project name.
    pub name: String,
    /// Release version.
    pub version: String,
    /// Optional project description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional project homepage URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Optional SPDX license expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional maintainer name/email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    /// Optional dist directory, accepted here for TOML table compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dist: Option<PathBuf>,
}
/// A requested operating system and architecture.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// Target operating system.
    pub os: String,
    /// Target architecture.
    pub arch: String,
    /// Optional ABI; currently unsupported for matrix builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}
/// An artifact and its optional builder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // Independent assertions and build options in the config schema.
pub struct Artifact {
    /// Artifact identifier.
    pub id: String,
    /// Prebuilt artifact path.
    pub path: PathBuf,
    /// Explicit Debian architecture of this executable; never inferred from its contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deb_architecture: Option<String>,
    /// Debian architecture assertions keyed by `os-arch` for matrix artifacts.
    /// These are user assertions, not inspection of the executable.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub deb_architectures: HashMap<String, String>,
    /// Assert that a non-matrix artifact is safe to share across Debian targets.
    /// Also requires `deb_architecture = "all"` for a Debian matrix package.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deb_target_neutral: bool,
    /// Explicit RPM architecture of this executable; never inferred.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpm_architecture: Option<String>,
    /// RPM architecture assertions keyed by `os-arch`; not binary inspection.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub rpm_architectures: HashMap<String, String>,
    /// Assert that a shared non-matrix artifact is target-neutral; requires `noarch`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rpm_target_neutral: bool,
    /// Asserted Arch Linux architecture of the executable; not inferred or verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pacman_architecture: Option<String>,
    /// Per-target Arch architecture assertions; these do not inspect binaries.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub pacman_architectures: HashMap<String, String>,
    /// Assert that a shared artifact is target-neutral; requires architecture `any`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pacman_target_neutral: bool,
    /// Asserted npm operating system of the executable, not inferred from its contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_os: Option<String>,
    /// Asserted npm CPU architecture of the executable, not inferred from its contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_cpu: Option<String>,
    /// Per-target npm platform assertions; values are not binary inspection.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub npm_platforms: HashMap<String, NpmPlatform>,
    /// Expand this artifact once per configured target; path must contain both placeholders.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub matrix: bool,
    /// Concrete target, populated by matrix expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// Rebuild even when the artifact already exists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rebuild: bool,
    /// Builder used when the file is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Builder>,
}
/// Build configuration; fields depend on the selected tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Builder {
    /// Builder name.
    pub tool: String,
    /// Literal command arguments for the command builder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argv: Option<String>,
    /// Cargo manifest path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_path: Option<String>,
    /// Cargo package or Go package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Cargo target triple.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Optional builder-specific output hint (the required artifact is always the temporary output file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    /// Source entry point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Odin source directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// C sources. Matrix builds accept literal paths, not compiler options or
    /// response files, and invoke Clang for the supported explicit target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Configuration for the host-only uv and preinstalled `PyInstaller` builder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<UvBuilder>,
    /// Configuration for the Ruby builder (Matz's Spinel AOT compiler, wrapper, or gem).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ruby: Option<ruby::RubyBuilder>,
    /// Extra environment variables passed to the builder process.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Extra literal flags appended to the builder command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    /// Internal hook identifier populated when `vpack.ts`/`vpack.js` defines `build.run(ctx)` or `build: (ctx) => ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_hook: Option<String>,
}
/// Explicit local inputs for a uv build. No dependencies are installed.
///
/// `PyInstaller` produces a dynamically linked one-file bundle, not a static
/// binary. It extracts files at runtime and depends on compatible host libraries,
/// including glibc. The project, interpreter, freezer and hooks must be trusted:
/// uv's offline mode is not a sandbox for their code. Dynamic imports may
/// require extra handling and are not hermetically discovered. Active builds
/// reject planned writes within the project; callers must prevent concurrent
/// filesystem mutation during validation and execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvBuilder {
    /// Absolute path to the uv executable.
    pub executable: PathBuf,
    /// Absolute path to a Python interpreter with `PyInstaller` already installed.
    pub python: PathBuf,
    /// Project directory; entry is resolved relative to this directory.
    pub project: PathBuf,
}
/// A package request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// Package format.
    pub format: String,
    /// Artifact identifiers.
    pub artifacts: Vec<String>,
    /// Concrete matrix target after expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// Debian-specific required metadata (only for `deb`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deb: Option<DebMetadata>,
    /// RPM-specific required metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpm: Option<RpmMetadata>,
    /// Metadata required to package executable artifacts with makepkg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pacman: Option<PacmanMetadata>,
    /// npm executable package metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm: Option<NpmMetadata>,
    /// Local .NET tool package metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nuget: Option<NugetMetadata>,
    /// Local Scoop manifest metadata; only valid with the `scoop` format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoop: Option<ScoopMetadata>,
    /// Local `WinGet` singleton manifest metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winget: Option<WingetMetadata>,
    /// Local Homebrew formula metadata; see [`BrewMetadata`] for restrictions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brew: Option<BrewMetadata>,
    /// Local cargo-binstall archive metadata; see [`CargoBinstallMetadata`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cargo_binstall: Option<CargoBinstallMetadata>,
    /// Opt-in remote raw executable installer configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_installer: Option<RemoteInstallerMetadata>,
    /// Windows MSI / `WiX` v4 metadata (`msi` / `wix`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msi: Option<msi::MsiMetadata>,
    /// Windows MSIX / `AppX` metadata (`msix` / `appx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msix: Option<msix::MsixMetadata>,
    /// Chocolatey metadata (`choco` / `chocolatey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choco: Option<choco::ChocoMetadata>,
    /// Linux Flatpak metadata (`flatpak`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak: Option<flatpak::FlatpakMetadata>,
    /// Docker / OCI container metadata (`docker` / `oci`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<docker::DockerMetadata>,
    /// `FreeBSD` Ports skeleton metadata (`ports`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<ports::PortsMetadata>,
    /// macOS `.pkg` installer metadata (`macos-pkg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos_pkg: Option<macos_pkg::MacosPkgMetadata>,
    /// Optional Go `text/template` filename override (`GoReleaser` Pro).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_template: Option<String>,
    /// Optional archive directory wrapper (`true` or custom template string).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_in_directory: Option<pro::WrapInDirectory>,
    /// Extra files bundled into `tar.*` and `zip` archives (e.g. README, LICENSE, completions).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<pro::ExtraFile>,
    /// Per-OS format overrides (e.g. `zip` on `windows` while `tar.gz` elsewhere).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub format_overrides: Vec<pro::FormatOverride>,
    /// Internal hook identifier populated when `vpack.ts`/`vpack.js` defines `package.run(ctx)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_hook: Option<String>,
}
/// Source and naming metadata for a pinned executable or a checksummed release.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteInstallerMetadata {
    /// Public HTTPS URL, without credentials, query, fragment, or port.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// Hexadecimal SHA-256 digest of the executable.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    /// Release asset name stem, or destination filename for a pinned executable.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// HTTPS release root, containing `v<VERSION>/` and optionally `latest.txt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Default version, or `latest`. Defaults to the project version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Latest version pointer at the release root. Defaults to `latest.txt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_file: Option<String>,
    /// Manifest in the version directory. Defaults to `SHA256SUMS.txt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksums_file: Option<String>,
    /// Archive filename pattern. Defaults to `{name}-{version}-{os}-{arch}{libc_suffix}.{ext}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_template: Option<String>,
    /// Executable filename, defaulting to `name` or the project name (plus `.exe` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin_name: Option<String>,
    /// Uppercase ASCII environment namespace. Defaults to the sanitized project name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_prefix: Option<String>,
    /// Linux libc suffix: `glibc` (default), `musl`, or an empty string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_libc: Option<String>,
    /// Supported release triples; empty allows all recognized triples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
}
/// Metadata for a local Homebrew formula for one existing executable archive.
///
/// The plan must contain exactly one package, with `format = "brew"`, no
/// artifacts or matrix targets, and no other package metadata. The default
/// host target list is permitted; `os` and `arch` declare the archive's target,
/// not a build target. The project name and `bin` are at most 100 bytes:
/// lowercase ASCII letters and digits in hyphen-separated words, each starting
/// with a letter. `bin` names one executable at the extracted archive root.
/// The project version is 1–100 ASCII alphanumerics or `.`, `_`, `+`, `-`.
///
/// The archive URL must end in `.tar.gz` (case-sensitive) or `.zip`
/// (case-insensitive). Both URLs require HTTPS and a DNS-style host of at
/// most 253 bytes with at least two nonempty dot-separated labels. Labels
/// are at most 63 bytes, contain only ASCII letters, digits or hyphens and cannot begin or end in a
/// hyphen; the final label contains only ASCII letters and cannot be `localhost`,
/// `local` or `internal`, case-insensitively. IP literals, credentials, ports,
/// queries and fragments are rejected. Paths allow only ASCII letters, digits,
/// `/`, `.`, `_`, `~`, and `-`; URLs are limited to 2048 bytes. No DNS lookup
/// is performed. Description and license must each be printable ASCII single
/// lines of at most 512 bytes, and must not be empty or whitespace-only.
///
/// [`package`] writes or replaces a local `.rb` formula and any requested
/// checksums. It does not fetch, verify the supplied hash, upload or publish.
/// Validation occurs before writing; subsequent I/O errors may leave the
/// distribution directory or earlier outputs in place. On Unix the formula
/// is written with mode 0644. Native Homebrew compatibility is not guaranteed.
///
/// This example uses placeholder author assertions and performs no network I/O:
///
/// ```
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let dir = tempfile::tempdir()?;
/// let host = ["example", "org"].join(".");
/// let config = format!(r#"
/// schema = 1
/// [project]
/// name = "hello"
/// version = "1.0"
/// [[package]]
/// format = "brew"
/// artifacts = []
/// [package.brew]
/// url = "https://{host}/hello.tar.gz"
/// sha256 = "{}"
/// os = "macos"
/// arch = "arm64"
/// bin = "hello"
/// description = "A tool"
/// homepage = "https://{host}"
/// license = "MIT"
/// "#, "a".repeat(64));
/// let mut plan: vaelpack_plan::Plan = toml::from_str(&config)?;
/// plan.dist = dir.path().join("dist");
/// vaelpack_plan::package(&plan)?;
/// assert!(plan.dist.join("hello.rb").is_file());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrewMetadata {
    /// Public HTTPS archive URL with a restricted ASCII path (single-platform mode).
    #[serde(default)]
    pub url: String,
    /// Author-supplied SHA-256, as 64 hexadecimal digits (single-platform mode).
    #[serde(default)]
    pub sha256: String,
    /// Target operating system: `macos` or `linux` (single-platform mode).
    #[serde(default)]
    pub os: String,
    /// Target architecture: `x86_64` or `arm64` (single-platform mode).
    #[serde(default)]
    pub arch: String,
    /// Executable filename at the extracted archive root.
    pub bin: String,
    /// Single-line printable description.
    pub description: String,
    /// Public HTTPS project homepage.
    pub homepage: String,
    /// Single-line printable license identifier.
    pub license: String,
    /// Multi-platform entries emitting `on_macos` / `on_linux` + `on_arm` / `on_intel` blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<BrewPlatformSpec>,
    /// Optional Homebrew kind (`"formula"` default or `"cask"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Optional macOS `.app` bundle name for Homebrew Cask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Optional Homebrew formula `test do` snippet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// Optional Homebrew `caveats` text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caveats: Option<String>,
}
/// One platform archive entry in a multi-platform Homebrew formula.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrewPlatformSpec {
    /// Public HTTPS `.tar.gz` or `.zip` archive URL.
    pub url: String,
    /// Author-supplied SHA-256 hex digest (64 hex chars).
    pub sha256: String,
    /// Target OS: `macos` or `linux`.
    pub os: String,
    /// Target architecture: `x86_64` or `arm64`.
    pub arch: String,
}
/// Metadata for one `WinGet` installer. URL reachability and the supplied digest
/// are not verified; no installer is downloaded, run, or published.
/// The URL is restricted to HTTPS with a DNS-style name, no port, credentials,
/// query, or fragment, and an unescaped ASCII path. DNS is not consulted.
/// Only a single manifest package without artifacts or matrix targets is supported.
/// The project version must contain 1–128 ASCII alphanumerics, `.`, `_`, `+`, or `-`.
/// Hosts are at most 253 bytes and require at least two nonempty DNS labels,
/// each at most 63 bytes, containing ASCII alphanumerics or hyphens and not
/// starting or ending with a hyphen. The final label is alphabetic, excluding
/// `localhost`, `local`, and `internal` case-insensitively; paths contain only ASCII alphanumerics,
/// `/`, `.`, `_`, `~`, and `-`. IP literals are not supported. The maximum URL
/// length is 2048 bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WingetMetadata {
    /// Identifier with 2–8 dot-separated segments, each 1–32 ASCII alphanumerics
    /// or hyphens, and at most 128 bytes total. The first segment cannot be a
    /// Windows device name such as `CON`, `COM1`, or `LPT1`, case-insensitively.
    pub identifier: String,
    /// Locale, currently restricted to `en-US`.
    pub locale: String,
    /// Publisher: 2–256 printable ASCII bytes, not whitespace-only.
    pub publisher: String,
    /// Package name: 2–256 printable ASCII bytes, not whitespace-only.
    pub name: String,
    /// License: 3–512 printable ASCII bytes, not whitespace-only.
    pub license: String,
    /// Short description: 3–256 printable ASCII bytes, not whitespace-only.
    pub description: String,
    /// Public HTTPS installer URL; no DNS lookup is performed (singleton mode).
    #[serde(default)]
    pub url: String,
    /// Author-supplied SHA256, exactly 64 hexadecimal digits, not verified (singleton mode).
    #[serde(default)]
    pub sha256: String,
    /// Author-asserted Windows architecture: `x86`, `x64`, `arm`, or `arm64` (singleton mode).
    #[serde(default)]
    pub architecture: String,
    /// Author-asserted installer type: `exe`, `msi`, `msix`, or `appx` (singleton mode).
    #[serde(default)]
    pub installer_type: String,
    /// Multi-installer list; when non-empty, emits multi-file `WinGet` 1.10 manifests
    /// (`<id>.yaml`, `<id>.installer.yaml`, and `<id>.locale.<locale>.yaml`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installers: Vec<WingetInstallerEntry>,
    /// Optional project homepage URL (`PackageUrl` in defaultLocale manifest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Optional publisher URL (`PublisherUrl` in defaultLocale manifest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher_url: Option<String>,
    /// Optional search tags (`Tags` in defaultLocale manifest).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}
/// One installer entry in a multi-file `WinGet` 1.10 manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WingetInstallerEntry {
    /// Windows architecture: `x86`, `x64`, `arm`, or `arm64`.
    pub architecture: String,
    /// Installer type: `exe`, `msi`, `msix`, `appx`, `zip`, or `portable`.
    pub installer_type: String,
    /// Public HTTPS installer URL.
    pub url: String,
    /// Author-supplied SHA-256 hex digest (64 hex chars).
    pub sha256: String,
    /// Relative executable path inside a ZIP installer (`NestedInstallerFiles`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_installer_relative_file_path: Option<String>,
    /// Portable CLI command alias inside a ZIP/portable installer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_command_alias: Option<String>,
}
/// Metadata for an existing public ZIP release asset. No asset is fetched or uploaded.
///
/// URLs are restricted to HTTPS, DNS-style names with at least two labels and an
/// alphabetic final label, and unescaped ASCII paths containing only letters,
/// digits, `/`, `.`, `_`, `~`, and `-`. Hosts are at most 253 bytes; each
/// nonempty label is at most 63 bytes, contains ASCII alphanumerics or hyphens,
/// and cannot start or end with a hyphen. URLs are at most 2048 bytes.
/// IP literals, ports, credentials, queries,
/// fragments, localhost, and names ending in `.localhost`, `.local`, or
/// `.internal` (case-insensitively) are rejected. No DNS lookup is performed:
/// public resolution, reachability, and the supplied digest are not verified.
/// Project and executable filenames use ASCII alphanumerics, `.`, `_`, and `-`,
/// start with an alphanumeric, do not end with `.`, and exclude Windows device
/// basenames. Versions use the same character set plus `+` and the same length
/// and endpoint restrictions. All three are limited to 100 bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoopMetadata {
    /// Public HTTPS ZIP URL without user information, query, or fragment (single-arch mode).
    #[serde(default)]
    pub url: String,
    /// Author-supplied SHA256 digest, exactly 64 hexadecimal digits; not verified locally.
    #[serde(default)]
    pub sha256: String,
    /// Scoop architecture: `32bit`, `64bit`, or `arm64` (single-arch mode).
    #[serde(default)]
    pub architecture: String,
    /// Multi-architecture map keyed by `32bit`, `64bit`, or `arm64`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub architectures: BTreeMap<String, ScoopArchSpec>,
    /// Executable filename at the archive root, without an alias.
    pub bin: String,
    /// Single-line description.
    pub description: String,
    /// Public HTTPS project homepage without user information, query, or fragment.
    pub homepage: String,
    /// Single-line license identifier.
    pub license: String,
    /// Optional Scoop `checkver.url` for automated version tracking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkver_url: Option<String>,
    /// Optional Scoop `autoupdate.url` template (e.g. `https://.../app-$version.zip`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoupdate_url: Option<String>,
}
/// Per-architecture ZIP download specification for a Scoop bucket manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoopArchSpec {
    /// Public HTTPS ZIP URL.
    pub url: String,
    /// Author-supplied SHA-256 hex digest (64 hex chars).
    pub sha256: String,
    /// Optional executable filename override (defaults to `ScoopMetadata.bin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<String>,
}
/// npm runtime platform and command name, asserted by the package author.
///
/// Native runtime libraries are the package author's responsibility; npm dependencies
/// cannot express system library requirements.
///
/// Matrix output is a local-tarball workflow: each target has a different filename
/// but the same npm name and version. An npm registry cannot publish those tarballs
/// as separate packages at the same name and version. Registry publishing and
/// automatic platform selection are not supported by this matrix packaging.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmMetadata {
    /// npm operating system, currently `linux`.
    #[serde(default)]
    pub os: String,
    /// npm CPU architecture, currently `x64` or `arm64`.
    #[serde(default)]
    pub cpu: String,
    /// Per-target platform assertions for matrix packages.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub platforms: HashMap<String, NpmPlatform>,
    /// Safe command name exposed through npm's bin links.
    pub bin: String,
}
/// Author-asserted npm platform; executable contents are not inspected.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmPlatform {
    /// npm operating system.
    pub os: String,
    /// npm CPU architecture.
    pub cpu: String,
}
/// Metadata for one local .NET tool package built by `dotnet pack`.
///
/// vpack directly invokes the configured `dotnet` host with a fixed
/// `dotnet pack --no-restore` argv, no shell, an empty `NuGet` source list, and
/// private home, CLI-home, and temporary directories. vpack itself never
/// restores, downloads, publishes, or installs a tool, and it redirects the
/// SDK's normal build output and generated `.nuspec` to a private scratch
/// directory.
///
/// The project file, imported SDK targets, and existing restore assets are
/// trusted inputs. `MSBuild` evaluates the project and may execute code from
/// the project, the SDK, and package-provided build assets. That code is not
/// sandboxed: it may access the network, read credentials available to the
/// process, or write files outside the redirected output paths. This feature
/// therefore makes no network-isolation, credential-isolation, or
/// source-immutability claim for arbitrary `MSBuild` code. The supported
/// project subset below rejects common declaration-level override and import
/// constructs, and the generated package is inspected, but neither is a
/// sandbox.
///
/// Supported project subset: a single-root `<Project Sdk="Microsoft.NET.Sdk">`
/// with `OutputType=Exe`, `PackAsTool=true`, an explicit `TargetFramework`,
/// `ToolCommandName`, `PackageId`, and `Version`. `PackageId` and `Version`
/// must equal this metadata and the plan version. Optional `AssemblyName`,
/// `PackageVersion`, and `IsPackable` are checked. Properties must not be
/// conditional, and property names are matched case-insensitively. The
/// project must not use `Import`, the `<Sdk>` element, `Choose`, `When`,
/// `Otherwise`, `Target`, `UsingTask`, `ProjectExtensions`, `ProjectReference`,
/// multiple roots, `TargetFrameworks`, runtime identifiers, custom
/// intermediate, output, publish, restore, assets, or nuspec paths, or implicit
/// `Directory.Build.props`, `Directory.Build.targets`,
/// `Directory.Packages.props`, or `global.json` found in the project directory
/// or its ancestors. Unknown properties and package-provided build assets
/// remain trusted.
///
/// The project must already be restored: `obj/project.assets.json` is
/// required. If it declares `PackageReference` or `PackageDownload`,
/// `packages` must name the absolute, preprovisioned `NuGet` global packages
/// folder used for that restore, and the assets file must record the same
/// folder. The folder must be outside the project root. vpack does not restore
/// or populate it. Without `packages`, a private empty folder is used and a
/// project with package references is rejected. The resulting
/// package is framework-dependent and requires a compatible .NET runtime. No
/// target-matrix, RID-specific, self-contained, or static-portability claim is
/// made; the generated package's identity, tool settings, single command,
/// target framework, entry point, and runtime configuration are verified
/// before it is written.
///
/// The produced package is inspected with fixed bounds: at most 256 MiB of
/// archive, 32 MiB of central directory, 4096 entries, 4096 bytes per entry
/// name, and 4096 bytes per entry comment. All central and local extra fields
/// are rejected, including malformed fields and ZIP64 overrides. Every central-directory header is parsed in sequence, variable
/// fields must fit the declared range, local offsets must point before the
/// central directory, and the sequence must end exactly at the end record.
/// ZIP64, multi-disk, non-adjacent central directories, archives without a
/// local file header at byte zero, and an additional end-record signature at
/// or after the bounded reader's allowed window start are rejected before the
/// zip reader is constructed. The reader is also bounded so its own EOCD
/// fallback cannot read earlier local data. Earlier local data is not scanned
/// for the end-record signature.
/// The nuspec is at most 1 MiB; tool settings and runtime configuration are at
/// most 64 KiB each. The runtime configuration must declare the project target
/// framework and one framework-dependent `Microsoft.NETCore.App` framework
/// with a fully numeric three-component version whose major and minor
/// components match the target framework; prerelease, build-suffixed,
/// self-contained, RID-specific, multi-framework, and ambiguous declarations
/// are rejected. This is structural inspection: it does not execute the tool or
/// prove that the entry point is runnable.
///
/// Packaging preflight rejects every planned write under the resolved project
/// root before any builder runs. This includes artifact build outputs, package
/// outputs, installer copies, checksum files, and a temporary directory under
/// the project. Every existing output-path component must be a regular
/// directory or file; symlinks and Windows reparse points are rejected before
/// canonicalization or any builder runs. Aliases of the project file are also
/// rejected. The distribution directory and the trusted packages folder must
/// therefore be outside the project root.
///
/// Every project root is traversed unconditionally before any builder runs,
/// even when all planned outputs are absent. The bounded traversal caches
/// regular project-file identities: at most 16,384 entries and depth 32. Every
/// symlink or Windows reparse point, including a directory junction, is
/// rejected rather than followed; hidden and VCS directories are traversed
/// rather than skipped. The traversal fails closed on errors, unsupported file
/// types, or bounds. Existing planned outputs are compared against the cached
/// identities. On Unix, any existing planned output with multiple hard links is
/// rejected. Windows uses the same traversal because stable hardlink counts are
/// unavailable.
///
/// The project path and every original ancestor component are inspected with
/// `symlink_metadata` before canonicalization; symlinks, Windows reparse
/// points, and non-directory intermediate components fail closed. These checks
/// assume a trusted, non-concurrently mutated filesystem and are preflight, not
/// race-free: trusted `MSBuild` code or concurrent mutation can still replace a
/// planned output after validation.
///
/// `package_id` follows `NuGet`'s restricted ASCII rules: 1–100 bytes,
/// letters, digits, `.`, `-`, and `_`, starting with a letter, digit, or
/// underscore, with no empty dot- or hyphen-separated segment. The plan
/// version must be normalized numeric `major.minor.patch` without leading
/// zeros. The configured executable must be an absolute path to a `dotnet`
/// host named `dotnet` or `dotnet.exe`; it is invoked directly, never through a
/// shell or a `PATH` lookup. Existing output files are never replaced: an
/// existing `<package_id>.<version>.nupkg` is rejected, and the final create
/// is no-clobber. Set `VPACK_DOTNET_DIAGNOSTICS=1` to inherit the child
/// output, which may contain local paths and project content.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NugetMetadata {
    /// Path to the trusted `.csproj`; must be a regular, non-symlink file.
    pub project: PathBuf,
    /// Absolute path to the explicitly selected .NET SDK host, named `dotnet`.
    pub executable: PathBuf,
    /// Package ID declared by the project and used for the output filename.
    pub package_id: String,
    /// Optional absolute, trusted, preprovisioned `NuGet` packages folder.
    ///
    /// Required when the project declares `PackageReference` or
    /// `PackageDownload`. The project's restore assets must record the same
    /// folder. vpack does not restore or populate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<PathBuf>,
}
/// Metadata for a local cargo-binstall-compatible release archive.
///
/// The plan must use `format = "cargo-binstall"` and reference exactly one
/// artifact. vpack writes a gzip-compressed tar archive named
/// `PROJECT-RUST_TARGET-vVERSION.tgz` containing
/// `PROJECT-RUST_TARGET-vVERSION/BIN`. `RUST_TARGET` is derived from the
/// package target. On Windows, the archive entry gains an `.exe` suffix.
///
/// This layout is meant to satisfy cargo-binstall's documented default release
/// lookup when `PROJECT` is the crate name, `VERSION` is the crate version,
/// `BIN` is the crate's Cargo binary name, and the crate's `repository` points
/// at the release host. `bin` must match that Cargo binary name exactly and
/// case-sensitively, without `.exe`; the artifact file itself may have a
/// different filename. Only a single-binary crate is compatible with the
/// default lookup, because each archive contains exactly one binary.
///
/// The default lookup does not cover every case. Its documented GitLab
/// behavior requires a release permanent asset link whose filepath is the
/// documented binaries path; an ordinary GitLab release asset is not
/// sufficient. For any host, tag, subcrate, or asset path the defaults do not
/// cover, the crate author must configure `pkg-url` (and possibly `bin-dir`)
/// in `[package.metadata.binstall]`. vpack does not read or write that table,
/// modify `Cargo.toml`, generate or validate that configuration, publish a
/// crate to a registry, upload a release asset, or choose a download URL.
///
/// Supported targets are Linux GNU, Windows MSVC, and macOS for `x86_64` and
/// `aarch64`; musl and universal targets are not produced. The artifact must
/// be a regular file. vpack does not verify that it was built from the
/// published crate, and the archive carries no checksum or signature that
/// cargo-binstall consumes. cargo-binstall downloads over HTTPS and verifies
/// signatures only when the crate's own metadata configures minisign; vpack
/// does not produce minisign signatures, and its detached `OpenPGP` signatures
/// are not used by cargo-binstall. These tests do not run cargo-binstall and
/// verify only the generated archive's name, contents, mode, and rejection
/// paths.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CargoBinstallMetadata {
    /// Cargo binary name, without a path or `.exe`, that cargo-binstall installs.
    pub bin: String,
}
/// Arch package metadata. The executable architecture is asserted separately on each artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PacmanMetadata {
    /// Package architecture, currently `x86_64` or `aarch64`.
    #[serde(default)]
    pub architecture: String,
    /// Package architecture assertions keyed by `os-arch`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub architectures: HashMap<String, String>,
    /// Short printable ASCII description.
    pub description: String,
    /// Packaging backend: `"makepkg"` (default), `"native"` (pure-Rust `.pkg.tar.gz`), or `"pkgbuild"` (`PKGBUILD` + `.SRCINFO`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Optional upstream project URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional SPDX license identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Optional runtime package dependencies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
}
/// Debian binary package metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebMetadata {
    /// Debian architecture for non-matrix packages. In matrix packages it may
    /// be omitted; if supplied, it must match every target.
    #[serde(default)]
    pub architecture: String,
    /// Debian architecture assertions keyed by `os-arch` for matrix packages,
    /// for example `linux-x86_64 = "amd64"` and `linux-aarch64 = "arm64"`.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub architectures: HashMap<String, String>,
    /// Maintainer identity, on a single line.
    pub maintainer: String,
    /// Short package description, on a single line.
    pub description: String,
}
/// RPM binary package metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpmMetadata {
    /// RPM architecture for legacy packages, or a matching assertion for matrix packages.
    #[serde(default)]
    pub architecture: String,
    /// RPM architecture assertions keyed by `os-arch` for matrix packages.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub architectures: HashMap<String, String>,
    /// RPM release identifier.
    pub release: String,
    /// License identifier.
    pub license: String,
    /// Short package summary.
    pub summary: String,
    /// Runtime requirements, e.g. `glibc >= 2:2.34-1` or `libc.so.6()(64bit)`.
    ///
    /// Each string is at most 512 ASCII bytes, contains no control characters,
    /// and consists of one capability token or three space-separated tokens:
    /// capability, operator (`=`, `<`, `<=`, `>`, `>=`), and EVR.
    /// Leading, trailing, and repeated spaces are accepted.
    /// A capability starts with an ASCII letter, digit, or `/`; subsequent
    /// characters are ASCII letters, digits, `.`, `_`, `+`, `-`, `/`, or
    /// balanced parentheses. `rpmlib(` prefixes and `/`-separated `.` or
    /// `..` components are rejected.
    /// EVR is `[epoch:]version[-release]`: epoch is nonempty ASCII digits;
    /// version and optional release are nonempty ASCII letters, digits, `.`,
    /// `_`, `+`, `~`, or `^`. Rich dependency expressions are unsupported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
}
/// Optional script hook.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// Script engine, currently `quickjs`.
    pub engine: String,
    /// Path to the script.
    pub path: PathBuf,
}
/// Checksum configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checksums {
    /// Hash algorithms to write.
    #[serde(default)]
    pub algorithms: Vec<String>,
    /// When `true`, write one `<output>.<algorithm>` file per output in addition to or instead of a combined manifest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub split: bool,
    /// Optional Go template for the combined checksum filename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_template: Option<String>,
}
/// Versioned release configuration and serializable plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Schema version.
    pub schema: u32,
    /// Release project.
    pub project: Project,
    /// Distribution directory.
    #[serde(default = "default_dist")]
    pub dist: PathBuf,
    /// Optional sub-configuration files merged into this plan (`GoReleaser` Pro `includes`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<PathBuf>,
    /// Optional monorepo scoping metadata (`GoReleaser` Pro).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monorepo: Option<pro::MonorepoConfig>,
    /// Requested checksums.
    #[serde(default)]
    pub checksum: Checksums,
    /// Requested matrix targets.
    #[serde(default = "host_targets", rename = "target")]
    pub targets: Vec<Target>,
    /// Architecture naming preset (`"vael"` default, `"go"`, `"rust"`, `"dotnet"`, `"node"`, `"debian"`, `"rpm"`, `"pacman"`, `"winget"`, `"scoop"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch_preset: Option<arch::ArchPreset>,
    /// Per-architecture display name overrides (keys accept canonical names or aliases, e.g. `amd64 = "x64"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arch_overrides: BTreeMap<String, String>,
    /// Artifact definitions.
    #[serde(default, rename = "artifact")]
    pub artifacts: Vec<Artifact>,
    /// Package requests.
    #[serde(default, rename = "package")]
    pub packages: Vec<Package>,
    /// Optional macOS universal (fat) binary definitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub universal_binaries: Vec<universal::UniversalBinaryConfig>,
    /// Optional integrated release SBOM configuration (`SPDX` 2.3 / `CycloneDX` 1.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sbom: Option<sbom::SbomConfig>,
    /// Optional changelog generation configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changelog: Option<changelog::ChangelogConfig>,
    /// Optional signing configuration (`gpg`, `cosign`, or `command`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign: Option<pro::SignConfig>,
    /// Optional snapshot release version template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<pro::SnapshotConfig>,
    /// Optional nightly release version template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nightly: Option<pro::NightlyConfig>,
    /// Optional literal-argv before/after hooks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<pro::HooksConfig>,
    /// Optional release announcement configuration for `vpack-notify`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announce: Option<pro::AnnounceConfig>,
    /// Optional hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Script>,
    /// Legacy flag; cross compilation is configured through matrix artifacts.
    #[serde(default)]
    pub cross_compile: bool,
    /// Path to the originating `vpack.ts` / `vpack.js` config module when loaded from JS/TS.
    #[serde(skip)]
    pub source_script: Option<PathBuf>,
    /// Discovered JS/TS lifecycle hook names on the originating config module.
    #[serde(skip)]
    pub js_hooks: Vec<String>,
}
impl Plan {
    /// Resolves the output/display architecture label for `raw_arch` using
    /// `arch_preset` (defaulting to Vaelpack's normalized `amd64`, `arm64`, `x86`, ...)
    /// and any explicit `arch_overrides`.
    #[must_use]
    pub fn display_arch(&self, raw_arch: &str) -> String {
        arch::resolve_display_arch(raw_arch, self.arch_preset, &self.arch_overrides)
    }
}

fn normalize_plan_targets(plan: &mut Plan) {
    for target in &mut plan.targets {
        target.arch = arch::normalize_arch(&target.arch);
    }
    for artifact in &mut plan.artifacts {
        if let Some(target) = &mut artifact.target {
            target.arch = arch::normalize_arch(&target.arch);
        }
    }
    for package in &mut plan.packages {
        if let Some(target) = &mut package.target {
            target.arch = arch::normalize_arch(&target.arch);
        }
    }
}

fn default_dist() -> PathBuf {
    "dist".into()
}
fn host_targets() -> Vec<Target> {
    vec![Target {
        os: std::env::consts::OS.into(),
        arch: arch::normalize_arch(std::env::consts::ARCH),
        abi: None,
    }]
}

/// Loads and validates a `vpack.ts`, `vpack.js`, TOML, or YAML release config and applies its hook.
///
/// # Errors
/// Returns an error for invalid, unsupported, or unreadable configuration.
pub fn load(path: &Path) -> Result<Plan, Error> {
    load_with_options(path, &LoadOptions::default())
}

/// Loads and validates a release config with explicit [`LoadOptions`] (snapshot, nightly, target filter).
///
/// # Errors
/// Returns an error for invalid, unsupported, or unreadable configuration.
pub fn load_with_options(path: &Path, opts: &LoadOptions) -> Result<Plan, Error> {
    let (mut value, source_script, js_hooks) = if js_config::is_script_config(path) {
        let (val, hooks) = js_config::eval_config(path, opts)?;
        (val, Some(path.to_path_buf()), hooks)
    } else {
        let input = fs::read_to_string(path).map_err(|e| io("cannot read config", path, e))?;
        let val: serde_json::Value = match path.extension().and_then(|v| v.to_str()) {
            Some("toml") => {
                let v: toml::Value = toml::from_str(&input).map_err(Error::Toml)?;
                serde_json::to_value(v).map_err(Error::Json)?
            }
            Some("yaml" | "yml") => serde_yaml::from_str(&input).map_err(Error::Yaml)?,
            _ => return Err("config must be TS, JS, TOML, or YAML".into()),
        };
        (val, None, Vec::new())
    };
    for key in ["sign", "notarize", "sbom", "notify"] {
        if value.get(key).is_some_and(serde_json::Value::is_boolean) {
            return Err(format!("{key} is not part of vpack").into());
        }
    }
    for key in ["notarize", "notify"] {
        if value.get(key).is_some() {
            return Err(format!("{key} is not part of vpack").into());
        }
    }
    let mut plan: Plan = serde_json::from_value(value.take()).map_err(Error::Json)?;
    plan.source_script = source_script;
    plan.js_hooks = js_hooks;
    if let Some(dist) = plan.project.dist.take() {
        plan.dist = dist;
    }
    let base_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    pro::merge_includes(base_dir, &mut plan, opts)?;
    normalize_plan_targets(&mut plan);
    pro::apply_release_mode(&mut plan, opts)?;
    pro::filter_targets(&mut plan, &opts.targets)?;
    validate(&plan)?;
    if let Some(script) = &plan.script {
        if !matches!(script.engine.as_str(), "quickjs" | "vaeljs") {
            return Err(format!("script engine {} is not implemented", script.engine).into());
        }
        if !vaelpack_script::AVAILABLE {
            return Err("script requires the quickjs feature".into());
        }
        let source = fs::read_to_string(&script.path)
            .map_err(|e| io("cannot read script", &script.path, e))?;
        let json = serde_json::to_string(&plan).map_err(Error::Json)?;
        let result = vaelpack_script::run(&source, &json)?;
        plan = serde_json::from_str(&result).map_err(Error::Json)?;
        normalize_plan_targets(&mut plan);
        validate(&plan)?;
    }
    if let Some(ref script_path) = plan.source_script.clone()
        && plan.js_hooks.iter().any(|h| h == "amend_plan")
        && let Some(updated) = js_config::run_hook(script_path, "amend_plan", &plan, opts)?
    {
        plan = updated;
        normalize_plan_targets(&mut plan);
        validate(&plan)?;
    }
    expand_matrix(&mut plan)?;
    validate(&plan)?;
    Ok(plan)
}
#[allow(clippy::too_many_lines)]
fn validate(plan: &Plan) -> Result<(), Error> {
    if plan.schema != 1 {
        return Err(format!("schema {} is not implemented", plan.schema).into());
    }
    arch::validate_overrides(&plan.arch_overrides)?;
    if plan.cross_compile {
        return Err("cross compilation is not implemented".into());
    }
    if plan.targets.is_empty() {
        return Err("at least one target is required".into());
    }
    let mut targets = std::collections::HashSet::new();
    for target in &plan.targets {
        if !valid_target(target) {
            return Err(format!(
                "unsupported target {}/{}",
                target.os,
                plan.display_arch(&target.arch)
            )
            .into());
        }
        if !targets.insert(target) {
            return Err("duplicate target".into());
        }
    }
    for artifact in &plan.artifacts {
        if let Some(builder) = &artifact.build
            && builder.tool == "dotnet"
            && builder.target.is_some()
        {
            return Err("dotnet target override is unsupported".into());
        }
        if let Some(target) = &artifact.target {
            if artifact.matrix || !plan.targets.contains(target) {
                return Err("invalid artifact target".into());
            }
            if let Some(builder) = &artifact.build {
                if builder.tool == "go"
                    && !matches!(
                        (target.os.as_str(), arch::CanonicalArch::parse(&target.arch)),
                        (
                            "linux" | "windows" | "macos",
                            Some(
                                arch::CanonicalArch::Amd64
                                    | arch::CanonicalArch::Arm64
                                    | arch::CanonicalArch::X86
                                    | arch::CanonicalArch::Arm
                                    | arch::CanonicalArch::Riscv64
                            )
                        )
                    )
                {
                    return Err("unsupported Go target".into());
                }
                if is_cargo_tool(&builder.tool) {
                    cargo_matrix_target(target)?;
                }
                if builder.tool == "zig" {
                    zig_matrix_target(target)?;
                }
                if builder.tool == "dotnet" {
                    dotnet_matrix_target(target)?;
                }
                if builder.tool == "odin" {
                    odin_matrix_target(target)?;
                    if builder.target.is_some() {
                        return Err(
                            "Odin target override is unsupported for matrix artifacts".into()
                        );
                    }
                }
                validate_bun_target(builder, artifact, target)?;
                validate_js_targets(builder, artifact, target)?;
                if !supports_matrix_reuse(&builder.tool) && *target != host_targets()[0] {
                    return Err(format!(
                        "builder {} does not support matrix target {}/{}",
                        builder.tool, target.os, target.arch
                    )
                    .into());
                }
                if is_cargo_tool(&builder.tool) && builder.target.is_some() {
                    return Err(
                        "cargo target override is not supported for matrix artifacts".into(),
                    );
                }
                if builder.tool == "zig" && builder.target.is_some() {
                    return Err("zig target override is not supported for matrix artifacts".into());
                }
            }
        }
    }
    if plan
        .artifacts
        .iter()
        .all(|a| !a.matrix && a.target.is_none())
        && plan.targets != host_targets()
    {
        return Err("non-host targets require matrix artifacts".into());
    }
    for a in &plan.checksum.algorithms {
        vaelpack_checksum::filename(a)?;
    }
    let mut ids = std::collections::HashSet::new();
    for a in &plan.artifacts {
        if !ids.insert(&a.id) {
            return Err("duplicate artifact id".into());
        }
        if a.rebuild && a.build.is_none() {
            return Err("rebuild requires a builder".into());
        }
    }
    Ok(())
}

fn is_cargo_tool(tool: &str) -> bool {
    matches!(tool, "cargo" | "rust")
}

fn supports_matrix_reuse(tool: &str) -> bool {
    matches!(
        tool,
        "go" | "cargo"
            | "rust"
            | "zig"
            | "dotnet"
            | "bun"
            | "odin"
            | "deno"
            | "node"
            | "cc"
            | "uv"
            | "ruby"
            | "script"
    )
}

fn node_target(builder: &Builder, target: Option<&Target>) -> Result<(), Error> {
    if builder.target.is_some() {
        return Err("Node target override is unsupported".into());
    }
    if std::env::consts::OS != "linux" || std::env::consts::ARCH != "x86_64" {
        return Err("Node SEA builds support only Linux x86_64 hosts".into());
    }
    if target.is_some_and(|target| *target != host_targets()[0]) {
        return Err("Node SEA requires the host target".into());
    }
    Ok(())
}

fn uv_inputs(builder: &Builder, target: Option<&Target>) -> Result<PathBuf, Error> {
    if builder.target.is_some() {
        return Err("uv target override is unsupported".into());
    }
    if std::env::consts::OS != "linux" || std::env::consts::ARCH != "x86_64" {
        return Err("uv builds require a Linux x86_64 host".into());
    }
    if target.is_some_and(|target| *target != host_targets()[0]) {
        return Err("uv builds require the host target".into());
    }
    let uv = builder
        .uv
        .as_ref()
        .ok_or("uv builder requires uv settings")?;
    if !uv.executable.is_absolute() || !uv.python.is_absolute() {
        return Err("uv executable and Python must be absolute paths".into());
    }
    let entry = builder.entry.as_ref().ok_or("builder requires entry")?;
    let path = Path::new(entry);
    if path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || entry.is_empty()
    {
        return Err("uv entry must be a project-relative path".into());
    }
    Ok(uv.project.join(path))
}

fn validate_js_targets(
    builder: &Builder,
    artifact: &Artifact,
    target: &Target,
) -> Result<(), Error> {
    if builder.tool != "deno" {
        return Ok(());
    }
    deno_matrix_target(target)?;
    if target.os == "windows" && artifact.path.extension().is_none_or(|ext| ext != "exe") {
        return Err("Deno Windows matrix output requires an .exe extension".into());
    }
    if builder.target.is_some() {
        return Err("Deno target override is unsupported for matrix artifacts".into());
    }
    Ok(())
}

fn validate_bun_target(
    builder: &Builder,
    artifact: &Artifact,
    target: &Target,
) -> Result<(), Error> {
    if builder.tool != "bun" {
        return Ok(());
    }
    bun_matrix_target(target)?;
    if target.os == "windows" && artifact.path.extension().is_none_or(|ext| ext != "exe") {
        return Err("Bun Windows matrix output requires an .exe extension".into());
    }
    if builder.target.is_some() {
        return Err("Bun target override is unsupported for matrix artifacts".into());
    }
    Ok(())
}
// Deliberately limited to common targets whose names have unambiguous mappings.
fn valid_target(target: &Target) -> bool {
    target.abi.is_none()
        && (matches!(
            (target.os.as_str(), arch::CanonicalArch::parse(&target.arch)),
            (
                "linux" | "windows" | "macos",
                Some(
                    arch::CanonicalArch::Amd64
                        | arch::CanonicalArch::Arm64
                        | arch::CanonicalArch::X86
                        | arch::CanonicalArch::Arm
                        | arch::CanonicalArch::Riscv64
                )
            )
        ) || *target == host_targets()[0])
}

fn cargo_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("i686-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm), None) => Ok("armv7-unknown-linux-gnueabihf"),
        ("linux", Some(CanonicalArch::Riscv64), None) => Ok("riscv64gc-unknown-linux-gnu"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("x86_64-pc-windows-msvc"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("aarch64-pc-windows-msvc"),
        ("windows", Some(CanonicalArch::X86), None) => Ok("i686-pc-windows-msvc"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("x86_64-apple-darwin"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("aarch64-apple-darwin"),
        _ => Err("unsupported Cargo matrix target".into()),
    }
}

fn zig_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64-linux-gnu"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("x86-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm), None) => Ok("arm-linux-gnueabihf"),
        ("linux", Some(CanonicalArch::Riscv64), None) => Ok("riscv64-linux-gnu"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("x86_64-windows-gnu"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("aarch64-windows-gnu"),
        ("windows", Some(CanonicalArch::X86), None) => Ok("x86-windows-gnu"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("x86_64-macos"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("aarch64-macos"),
        _ => Err("unsupported Zig matrix target".into()),
    }
}

fn cc_matrix_target(target: &Target) -> Result<&'static str, Error> {
    if target.os == "linux"
        && arch::CanonicalArch::parse(&target.arch) == Some(arch::CanonicalArch::Amd64)
        && target.abi.is_none()
    {
        Ok("x86_64-unknown-linux-gnu")
    } else {
        Err("unsupported C matrix target".into())
    }
}

fn cc_build_host_supported(os: &str, arch: &str) -> bool {
    os == "linux" && arch::CanonicalArch::parse(arch) == Some(arch::CanonicalArch::Amd64)
}

fn dotnet_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("linux-x64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("linux-arm64"),
        ("linux", Some(CanonicalArch::Arm), None) => Ok("linux-arm"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("win-x64"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("win-arm64"),
        ("windows", Some(CanonicalArch::X86), None) => Ok("win-x86"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("osx-x64"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("osx-arm64"),
        _ => Err("unsupported dotnet matrix target".into()),
    }
}

fn bun_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("bun-linux-x64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("bun-linux-arm64"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("bun-windows-x64"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("bun-windows-arm64"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("bun-darwin-x64"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("bun-darwin-arm64"),
        _ => Err("unsupported Bun matrix target".into()),
    }
}

fn deno_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64-unknown-linux-gnu"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64-unknown-linux-gnu"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("x86_64-pc-windows-msvc"),
        ("windows", Some(CanonicalArch::Arm64), None) => Ok("aarch64-pc-windows-msvc"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("x86_64-apple-darwin"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("aarch64-apple-darwin"),
        _ => Err("unsupported Deno matrix target".into()),
    }
}

fn odin_matrix_target(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("linux_amd64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("linux_arm64"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("linux_i386"),
        ("windows", Some(CanonicalArch::Amd64), None) => Ok("windows_amd64"),
        ("windows", Some(CanonicalArch::X86), None) => Ok("windows_i386"),
        ("macos", Some(CanonicalArch::Amd64), None) => Ok("darwin_amd64"),
        ("macos", Some(CanonicalArch::Arm64), None) => Ok("darwin_arm64"),
        _ => Err("unsupported Odin matrix target".into()),
    }
}

fn odin_build_target(builder: &Builder, target: &Target) -> Result<&'static str, Error> {
    if builder.target.is_some() {
        return Err("Odin target override is unsupported for matrix artifacts".into());
    }
    let value = odin_matrix_target(target)?;
    if target.os == "windows" && !cfg!(target_os = "windows") {
        return Err(
            "Odin Windows cross-compilation is unsupported without Windows SDK configuration"
                .into(),
        );
    }
    Ok(value)
}

fn validate_matrix_installer(plan: &Plan, package: &Package) -> Result<(), Error> {
    if !package.format.starts_with("install.") {
        return Ok(());
    }
    if package.artifacts.len() != 1 {
        return Err("installer requires exactly one artifact".into());
    }
    let artifact = plan
        .artifacts
        .iter()
        .find(|artifact| artifact.id == package.artifacts[0])
        .ok_or("unknown package artifact")?;
    let filename = artifact
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid artifact filename")?;
    if !filename.contains("{os}") || !filename.contains("{arch}") {
        return Err("matrix installer artifact filename requires {os} and {arch}".into());
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn expand_matrix(plan: &mut Plan) -> Result<(), Error> {
    validate_deb_assertion_keys(plan)?;
    validate_rpm_assertion_keys(plan)?;
    validate_pacman_assertion_keys(plan)?;
    validate_npm_assertion_keys(plan)?;
    let mut artifacts = Vec::new();
    let mut expanded = HashMap::new();
    for artifact in &plan.artifacts {
        if !artifact.matrix {
            artifacts.push(artifact.clone());
            continue;
        }
        if artifact.target.is_some() {
            return Err("matrix artifact cannot specify target".into());
        }
        let path = artifact.path.to_str().ok_or("invalid matrix path")?;
        if !path.contains("{os}") || !path.contains("{arch}") {
            return Err("matrix artifact path requires {os} and {arch}".into());
        }
        let mut ids = Vec::new();
        for target in &plan.targets {
            let display_arch = plan.display_arch(&target.arch);
            let mut item = artifact.clone();
            item.id = format!("{}-{}-{display_arch}", artifact.id, target.os);
            item.path = path
                .replace("{os}", &target.os)
                .replace("{arch}", &display_arch)
                .into();
            item.matrix = false;
            item.target = Some(target.clone());
            ids.push(item.id.clone());
            artifacts.push(item);
        }
        expanded.insert(artifact.id.clone(), ids);
    }
    let mut packages = Vec::new();
    for package in &plan.packages {
        let has_matrix = package.artifacts.iter().any(|id| expanded.contains_key(id));
        if !has_matrix {
            packages.push(package.clone());
            continue;
        }
        validate_matrix_installer(plan, package)?;
        if package.target.is_some()
            || !matches!(
                package.format.as_str(),
                "zip"
                    | "tar"
                    | "tar.gz"
                    | "tar.xz"
                    | "tar.zst"
                    | "binary"
                    | "custom"
                    | "deb"
                    | "rpm"
                    | "pacman"
                    | "macos-pkg"
                    | "npm"
                    | "cargo-binstall"
                    | "install.sh"
                    | "install.ps1"
                    | "docker"
                    | "oci"
            )
        {
            return Err(
                "matrix packages support only Debian, RPM, pacman, npm, cargo-binstall, installers, zip and tar archives"
                    .into(),
            );
        }
        for (index, target) in plan.targets.iter().enumerate() {
            let mut item = package.clone();
            item.target = Some(target.clone());
            if let Some(override_fmt) = package
                .format_overrides
                .iter()
                .find(|ov| ov.os == target.os)
            {
                item.format.clone_from(&override_fmt.format);
            }
            if package.format == "deb" {
                prepare_deb_matrix_package(plan, package, &mut item, target)?;
            }
            if package.format == "rpm" {
                prepare_rpm_matrix_package(plan, package, &mut item, target)?;
            }
            if package.format == "pacman" {
                prepare_pacman_matrix_package(plan, package, &mut item, target)?;
            }
            if package.format == "npm" {
                prepare_npm_matrix_package(plan, package, &mut item, target)?;
            }
            item.artifacts = package
                .artifacts
                .iter()
                .map(|id| {
                    expanded
                        .get(id)
                        .map_or_else(|| id.clone(), |ids| ids[index].clone())
                })
                .collect();
            packages.push(item);
        }
    }
    plan.packages = packages;
    plan.artifacts = artifacts;
    Ok(())
}

// Never print assertion values, paths, or unbounded/control-bearing identifiers.
fn diagnostic_identifier(value: &str) -> &str {
    if !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
    {
        value
    } else {
        "<redacted>"
    }
}

fn validate_npm_assertion_keys(plan: &Plan) -> Result<(), Error> {
    for artifact in &plan.artifacts {
        let targets: Vec<_> = if artifact.matrix {
            plan.targets.iter().collect()
        } else {
            artifact.target.iter().collect()
        };
        check_npm_keys(&artifact.npm_platforms, &targets)?;
    }
    for package in &plan.packages {
        if let Some(npm) = &package.npm {
            let matrix = package
                .artifacts
                .iter()
                .any(|id| plan.artifacts.iter().any(|a| a.id == *id && a.matrix));
            let targets: Vec<_> = if matrix {
                plan.targets.iter().collect()
            } else {
                package.target.iter().collect()
            };
            check_npm_keys(&npm.platforms, &targets)?;
        }
    }
    Ok(())
}

fn check_npm_keys(map: &HashMap<String, NpmPlatform>, targets: &[&Target]) -> Result<(), Error> {
    if map.keys().any(|key| !target_key_matches(key, targets)) {
        return Err("npm matrix assertion has unknown target key".into());
    }
    Ok(())
}

fn lookup_target_map<'a, V>(map: &'a HashMap<String, V>, target: &Target) -> Option<&'a V> {
    let canonical = format!("{}-{}", target.os, arch::normalize_arch(&target.arch));
    map.get(&canonical).or_else(|| {
        map.iter()
            .find(|(k, _)| arch::normalize_target_key(k) == canonical)
            .map(|(_, v)| v)
    })
}

fn target_key_matches(key: &str, targets: &[&Target]) -> bool {
    let normalized = arch::normalize_target_key(key);
    targets
        .iter()
        .any(|target| normalized == format!("{}-{}", target.os, arch::normalize_arch(&target.arch)))
}

fn npm_target(target: &Target) -> Result<(&'static str, &'static str), Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok(("linux", "x64")),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok(("linux", "arm64")),
        _ => Err("unsupported npm matrix target or ABI".into()),
    }
}

fn check_npm_assertion(
    map: &HashMap<String, NpmPlatform>,
    target: &Target,
    os: &str,
    cpu: &str,
) -> Result<(), Error> {
    match lookup_target_map(map, target) {
        Some(platform) if platform.os == os && platform.cpu == cpu => Ok(()),
        _ => Err("npm matrix platform assertion missing or mismatched".into()),
    }
}

fn prepare_npm_matrix_package(
    plan: &Plan,
    package: &Package,
    item: &mut Package,
    target: &Target,
) -> Result<(), Error> {
    let (os, cpu) = npm_target(target)?;
    if package.artifacts.len() != 1 {
        return Err("npm requires exactly one matrix artifact".into());
    }
    let artifact = plan
        .artifacts
        .iter()
        .find(|a| a.id == package.artifacts[0])
        .ok_or("unknown artifact")?;
    if !artifact.matrix {
        return Err("npm requires a matrix artifact".into());
    }
    check_npm_assertion(&artifact.npm_platforms, target, os, cpu)?;
    if artifact.npm_os.as_deref().is_some_and(|v| v != os)
        || artifact.npm_cpu.as_deref().is_some_and(|v| v != cpu)
    {
        return Err("npm legacy artifact assertion mismatched".into());
    }
    let metadata = item.npm.as_mut().ok_or("npm requires metadata")?;
    check_npm_assertion(&metadata.platforms, target, os, cpu)?;
    if (!metadata.os.is_empty() && metadata.os != os)
        || (!metadata.cpu.is_empty() && metadata.cpu != cpu)
    {
        return Err("npm legacy package assertion mismatched".into());
    }
    metadata.os = os.into();
    metadata.cpu = cpu.into();
    Ok(())
}

fn validate_deb_assertion_keys(plan: &Plan) -> Result<(), Error> {
    for artifact in &plan.artifacts {
        let targets: Vec<_> = if artifact.matrix {
            plan.targets.iter().collect()
        } else {
            artifact.target.iter().collect()
        };
        let owner = format!("artifact {}", diagnostic_identifier(&artifact.id));
        check_deb_keys(&artifact.deb_architectures, &targets, &owner)?;
    }
    for package in &plan.packages {
        if let Some(deb) = &package.deb {
            let matrix = package.artifacts.iter().any(|id| {
                plan.artifacts
                    .iter()
                    .any(|artifact| artifact.id == *id && artifact.matrix)
            });
            let targets: Vec<_> = if matrix {
                plan.targets.iter().collect()
            } else {
                package.target.iter().collect()
            };
            check_deb_keys(&deb.architectures, &targets, "package")?;
        }
    }
    Ok(())
}

fn check_deb_keys(
    map: &HashMap<String, String>,
    targets: &[&Target],
    owner: &str,
) -> Result<(), Error> {
    let mut invalid: Vec<_> = map
        .keys()
        .filter(|key| !target_key_matches(key, targets))
        .collect();
    invalid.sort();
    if let Some(key) = invalid.first() {
        return Err(format!(
            "deb matrix {owner} assertion has unknown target key {}",
            diagnostic_identifier(key)
        )
        .into());
    }
    Ok(())
}

fn check_deb_assertion(
    plan: &Plan,
    map: &HashMap<String, String>,
    target: &Target,
    architecture: &str,
    owner: &str,
) -> Result<(), Error> {
    let key = format!("{}-{}", target.os, plan.display_arch(&target.arch));
    let problem = match lookup_target_map(map, target) {
        None => "missing",
        Some(value) if value != architecture => "mismatched",
        Some(_) => return Ok(()),
    };
    Err(format!(
        "deb matrix {owner} architecture assertion {problem} for target {key}; expected {architecture}"
    )
    .into())
}

fn neutral_deb_error(id: &str) -> Error {
    format!(
        "deb matrix shared artifact {} requires deb_target_neutral=true and deb_architecture=all",
        diagnostic_identifier(id)
    )
    .into()
}

fn prepare_deb_matrix_package(
    plan: &Plan,
    package: &Package,
    item: &mut Package,
    target: &Target,
) -> Result<(), Error> {
    let architecture = deb_target_architecture(target)?;
    let deb = item.deb.as_mut().ok_or("deb requires metadata")?;
    check_deb_assertion(plan, &deb.architectures, target, architecture, "package")?;
    if !deb.architecture.is_empty() && deb.architecture != architecture {
        return Err(format!("deb matrix package legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, plan.display_arch(&target.arch)).into());
    }
    deb.architecture = architecture.into();
    for id in &package.artifacts {
        let artifact = plan
            .artifacts
            .iter()
            .find(|a| &a.id == id)
            .ok_or("unknown artifact")?;
        if artifact.matrix {
            let owner = format!("artifact {}", diagnostic_identifier(id));
            check_deb_assertion(
                plan,
                &artifact.deb_architectures,
                target,
                architecture,
                &owner,
            )?;
            if artifact
                .deb_architecture
                .as_deref()
                .is_some_and(|value| value != architecture)
            {
                return Err(format!("deb matrix {owner} legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, plan.display_arch(&target.arch)).into());
            }
        } else if !artifact.deb_target_neutral
            || artifact.deb_architecture.as_deref() != Some("all")
        {
            return Err(neutral_deb_error(id));
        }
    }
    Ok(())
}

fn deb_target_architecture(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("amd64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("arm64"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("i386"),
        ("linux", Some(CanonicalArch::Arm), None) => Ok("armhf"),
        ("linux", Some(CanonicalArch::Riscv64), None) => Ok("riscv64"),
        _ => Err("unsupported Debian matrix target or ABI".into()),
    }
}

fn validate_rpm_assertion_keys(plan: &Plan) -> Result<(), Error> {
    for artifact in &plan.artifacts {
        let targets: Vec<_> = if artifact.matrix {
            plan.targets.iter().collect()
        } else {
            artifact.target.iter().collect()
        };
        let owner = format!("artifact {}", diagnostic_identifier(&artifact.id));
        check_rpm_keys(&artifact.rpm_architectures, &targets, &owner)?;
    }
    for package in &plan.packages {
        if let Some(rpm) = &package.rpm {
            let matrix = package.artifacts.iter().any(|id| {
                plan.artifacts
                    .iter()
                    .any(|artifact| artifact.id == *id && artifact.matrix)
            });
            let targets: Vec<_> = if matrix {
                plan.targets.iter().collect()
            } else {
                package.target.iter().collect()
            };
            check_rpm_keys(&rpm.architectures, &targets, "package")?;
        }
    }
    Ok(())
}

fn check_rpm_keys(
    map: &HashMap<String, String>,
    targets: &[&Target],
    owner: &str,
) -> Result<(), Error> {
    let mut invalid: Vec<_> = map
        .keys()
        .filter(|key| !target_key_matches(key, targets))
        .collect();
    invalid.sort();
    if let Some(key) = invalid.first() {
        return Err(format!(
            "rpm matrix {owner} assertion has unknown target key {}",
            diagnostic_identifier(key)
        )
        .into());
    }
    Ok(())
}

fn check_rpm_assertion(
    map: &HashMap<String, String>,
    target: &Target,
    architecture: &str,
    owner: &str,
) -> Result<(), Error> {
    let key = format!("{}-{}", target.os, target.arch);
    let problem = match lookup_target_map(map, target) {
        None => "missing",
        Some(value) if value != architecture => "mismatched",
        Some(_) => return Ok(()),
    };
    Err(format!(
        "rpm matrix {owner} architecture assertion {problem} for target {key}; expected {architecture}"
    )
    .into())
}

fn neutral_rpm_error(id: &str) -> Error {
    format!(
        "rpm matrix shared artifact {} requires rpm_target_neutral=true and rpm_architecture=noarch",
        diagnostic_identifier(id)
    )
    .into()
}

fn prepare_rpm_matrix_package(
    plan: &Plan,
    package: &Package,
    item: &mut Package,
    target: &Target,
) -> Result<(), Error> {
    let architecture = rpm_target_architecture(target)?;
    let rpm = item.rpm.as_mut().ok_or("rpm requires metadata")?;
    check_rpm_assertion(&rpm.architectures, target, architecture, "package")?;
    if !rpm.architecture.is_empty() && rpm.architecture != architecture {
        return Err(format!("rpm matrix package legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, target.arch).into());
    }
    rpm.architecture = architecture.into();
    for id in &package.artifacts {
        let artifact = plan
            .artifacts
            .iter()
            .find(|a| &a.id == id)
            .ok_or("unknown artifact")?;
        if artifact.matrix {
            let owner = format!("artifact {}", diagnostic_identifier(id));
            check_rpm_assertion(&artifact.rpm_architectures, target, architecture, &owner)?;
            if artifact
                .rpm_architecture
                .as_deref()
                .is_some_and(|value| value != architecture)
            {
                return Err(format!("rpm matrix {owner} legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, target.arch).into());
            }
        } else if artifact.target.is_some()
            || !artifact.rpm_target_neutral
            || artifact.rpm_architecture.as_deref() != Some("noarch")
        {
            return Err(neutral_rpm_error(id));
        }
    }
    Ok(())
}

fn rpm_target_architecture(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("i686"),
        ("linux", Some(CanonicalArch::Arm), None) => Ok("armv7hl"),
        ("linux", Some(CanonicalArch::Riscv64), None) => Ok("riscv64"),
        _ => Err("unsupported RPM matrix target or ABI".into()),
    }
}

fn validate_pacman_assertion_keys(plan: &Plan) -> Result<(), Error> {
    for artifact in &plan.artifacts {
        let targets: Vec<_> = if artifact.matrix {
            plan.targets.iter().collect()
        } else {
            artifact.target.iter().collect()
        };
        let owner = format!("artifact {}", diagnostic_identifier(&artifact.id));
        check_pacman_keys(&artifact.pacman_architectures, &targets, &owner)?;
    }
    for package in &plan.packages {
        if let Some(pacman) = &package.pacman {
            let matrix = package.artifacts.iter().any(|id| {
                plan.artifacts
                    .iter()
                    .any(|artifact| artifact.id == *id && artifact.matrix)
            });
            let targets: Vec<_> = if matrix {
                plan.targets.iter().collect()
            } else {
                package.target.iter().collect()
            };
            check_pacman_keys(&pacman.architectures, &targets, "package")?;
        }
    }
    Ok(())
}

fn check_pacman_keys(
    map: &HashMap<String, String>,
    targets: &[&Target],
    owner: &str,
) -> Result<(), Error> {
    let mut invalid: Vec<_> = map
        .keys()
        .filter(|key| !target_key_matches(key, targets))
        .collect();
    invalid.sort();
    if let Some(key) = invalid.first() {
        return Err(format!(
            "pacman matrix {owner} assertion has unknown target key {}",
            diagnostic_identifier(key)
        )
        .into());
    }
    Ok(())
}

fn check_pacman_assertion(
    map: &HashMap<String, String>,
    target: &Target,
    architecture: &str,
    owner: &str,
) -> Result<(), Error> {
    let key = format!("{}-{}", target.os, target.arch);
    let problem = match lookup_target_map(map, target) {
        None => "missing",
        Some(value) if value != architecture => "mismatched",
        Some(_) => return Ok(()),
    };
    Err(format!(
        "pacman matrix {owner} architecture assertion {problem} for target {key}; expected {architecture}"
    )
    .into())
}

fn neutral_pacman_error(id: &str) -> Error {
    format!(
        "pacman matrix shared artifact {} requires pacman_target_neutral=true and pacman_architecture=any",
        diagnostic_identifier(id)
    )
    .into()
}

fn prepare_pacman_matrix_package(
    plan: &Plan,
    package: &Package,
    item: &mut Package,
    target: &Target,
) -> Result<(), Error> {
    let architecture = pacman_target_architecture(target)?;
    let pacman = item.pacman.as_mut().ok_or("pacman requires metadata")?;
    check_pacman_assertion(&pacman.architectures, target, architecture, "package")?;
    if !pacman.architecture.is_empty() && pacman.architecture != architecture {
        return Err(format!("pacman matrix package legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, target.arch).into());
    }
    pacman.architecture = architecture.into();
    for id in &package.artifacts {
        let artifact = plan
            .artifacts
            .iter()
            .find(|a| &a.id == id)
            .ok_or("unknown artifact")?;
        if artifact.matrix {
            let owner = format!("artifact {}", diagnostic_identifier(id));
            check_pacman_assertion(&artifact.pacman_architectures, target, architecture, &owner)?;
            if artifact
                .pacman_architecture
                .as_deref()
                .is_some_and(|value| value != architecture)
            {
                return Err(format!("pacman matrix {owner} legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, target.arch).into());
            }
        } else if artifact.target.is_some()
            || !artifact.pacman_target_neutral
            || artifact.pacman_architecture.as_deref() != Some("any")
        {
            return Err(neutral_pacman_error(id));
        }
    }
    Ok(())
}

fn pacman_target_architecture(target: &Target) -> Result<&'static str, Error> {
    use arch::CanonicalArch;
    match (
        target.os.as_str(),
        CanonicalArch::parse(&target.arch),
        target.abi.as_deref(),
    ) {
        ("linux", Some(CanonicalArch::Amd64), None) => Ok("x86_64"),
        ("linux", Some(CanonicalArch::Arm64), None) => Ok("aarch64"),
        ("linux", Some(CanonicalArch::X86), None) => Ok("i686"),
        ("linux", Some(CanonicalArch::Riscv64), None) => Ok("riscv64"),
        _ => Err("unsupported pacman matrix target or ABI".into()),
    }
}

/// Builds literal argv for a configured builder, without executing a shell.
///
/// Uses the host target for .NET. For matrix targets, use
/// [`builder_argv_for_target`]. Cargo and Zig matrix execution adds
/// target-specific arguments after this helper returns.
/// Node requires a configuration file; use [`prepare_node_sea`] instead.
///
/// # Errors
/// Returns an error for unsupported tools or missing required fields.
pub fn builder_argv(builder: &Builder, output: &Path) -> Result<Vec<String>, Error> {
    builder_argv_for_target(builder, output, None)
}

/// Builds literal argv for a configured builder and optional matrix target.
///
/// .NET uses the supplied target or the host when absent. Bun, Deno and Odin use
/// the supplied matrix target. C matrix builds use Clang with an explicit
/// Linux x86-64 GNU target, only on a Linux x86-64 host; they require a
/// compatible linker and sysroot.
/// This argv helper rejects Odin Windows
/// targets on non-Windows hosts because SDK and linker configuration are not
/// exposed. Planning and reusing prebuilt artifacts do not invoke this helper.
/// Other cross targets require suitable external linkers and SDKs; a mapping
/// does not guarantee linking succeeds. Cargo and Zig matrix execution adds
/// target-specific arguments separately; Go sets target environment variables.
/// Node requires a configuration file; use [`prepare_node_sea`] instead.
///
/// # Errors
/// Returns an error for unsupported tools, targets, target overrides, or missing required fields.
pub fn builder_argv_for_target(
    builder: &Builder,
    output: &Path,
    target: Option<&Target>,
) -> Result<Vec<String>, Error> {
    let out = output.to_str().ok_or("invalid output path")?.to_owned();
    let required = |value: &Option<String>, name| {
        value
            .clone()
            .ok_or_else(|| format!("builder requires {name}"))
    };
    let mut argv = match builder.tool.as_str() {
        "command" => neotales_args::split(&required(&builder.argv, "argv")?)
            .into_iter()
            .map(|arg| if arg == "{out}" { out.clone() } else { arg })
            .collect(),
        "cargo" | "rust" => {
            let mut args = vec!["cargo".into(), "build".into(), "--release".into()];
            for (flag, value) in [
                ("--manifest-path", &builder.manifest_path),
                ("-p", &builder.package),
                ("--target", &builder.target),
            ] {
                if let Some(value) = value {
                    args.extend([flag.into(), value.clone()]);
                }
            }
            args
        }
        "dotnet" => dotnet_builder_argv(builder, output, target)?,
        "go" => vec![
            "go".into(),
            "build".into(),
            "-o".into(),
            out,
            required(&builder.package, "package")?,
        ],
        "zig" => vec![
            "zig".into(),
            "build-exe".into(),
            "-O".into(),
            "ReleaseSafe".into(),
            format!("-femit-bin={out}"),
            required(&builder.entry, "entry")?,
        ],
        "odin" => vec![
            "odin".into(),
            "build".into(),
            required(&builder.dir, "dir")?,
            format!("-out:{out}"),
            "-o:speed".into(),
        ],
        "cc" => cc_builder_argv(builder, out, target)?,
        "deno" => vec![
            "deno".into(),
            "compile".into(),
            "--output".into(),
            out,
            required(&builder.entry, "entry")?,
        ],
        "bun" => vec![
            "bun".into(),
            "build".into(),
            "--compile".into(),
            "--outfile".into(),
            out,
            required(&builder.entry, "entry")?,
        ],
        "ruby" => ruby::builder_argv(builder, &out, target)?,
        "node" => return Err("Node requires prepare_node_sea".into()),
        "uv" => return Err("uv requires a private build directory".into()),
        name => return Err(format!("builder {name} is not implemented").into()),
    };
    if !builder.flags.is_empty() && !matches!(builder.tool.as_str(), "command" | "cc") {
        argv.extend(builder.flags.iter().cloned());
    }
    add_javascript_target(&mut argv, builder, target)?;
    if let Some(target) = target
        && builder.tool == "odin"
    {
        argv.push(format!("-target:{}", odin_build_target(builder, target)?));
    }
    if argv.is_empty() {
        return Err("builder argv is empty".into());
    }
    Ok(argv)
}

fn cc_builder_argv(
    builder: &Builder,
    out: String,
    target: Option<&Target>,
) -> Result<Vec<String>, Error> {
    let mut argv =
        if let Some(target) = target {
            if builder.target.is_some() {
                return Err("C target override is unsupported for matrix artifacts".into());
            }
            if builder.sources.iter().any(|source| {
                source.is_empty() || source.starts_with('-') || source.starts_with('@')
            }) {
                return Err("C matrix sources must be literal file paths".into());
            }
            let triple = cc_matrix_target(target)?;
            if !cc_build_host_supported(std::env::consts::OS, std::env::consts::ARCH) {
                return Err("C matrix builds require a Linux x86-64 host".into());
            }
            vec![
                "clang".into(),
                format!("--target={triple}"),
                "-O2".into(),
                "-o".into(),
                out,
            ]
        } else {
            vec!["cc".into(), "-O2".into(), "-o".into(), out]
        };
    if builder.sources.is_empty() {
        return Err("builder requires sources".into());
    }
    argv.extend(builder.sources.clone());
    Ok(argv)
}

/// The literal command and JSON configuration for a Node SEA build.
pub struct NodeSeaPreparation {
    /// Program and arguments, to execute without shell interpretation.
    pub argv: Vec<String>,
    /// JSON to write to the config path supplied to [`prepare_node_sea`].
    pub config_json: String,
}

/// Prepares a host-only Node SEA command without filesystem side effects.
///
/// Write the returned JSON to `config_path` before executing `argv` in the
/// same working directory used to call this function, and keep it available
/// until Node exits. Relative paths are resolved against that directory.
/// Existing symlink destinations and detectable aliases between entry, config
/// and output are rejected. These checks are not a sandbox: the caller must
/// ensure the paths are distinct and must prevent filesystem or working-directory
/// changes between preparation, writing the config, and Node's completion.
/// Aliases not observable through canonical paths or same-file checks remain the
/// caller's responsibility.
/// Requires Linux `x86_64`, a native Node supporting `--build-sea`, and one
/// already-bundled `CommonJS` entry. It does not bundle dependencies or sign.
/// The result may require compatible host shared libraries at runtime.
///
/// # Errors
/// Rejects non-Node builders, missing entries, unsupported hosts or targets,
/// target overrides, non-UTF-8 paths, detectable path collisions and inaccessible
/// filesystem metadata.
///
/// # Example
///
/// This example is compiled but not run by doctests: it requires Linux x86-64,
/// a compatible Node executable and an existing bundled `CommonJS` entry.
///
/// ```no_run
/// use vaelpack_plan::{Builder, prepare_node_sea};
/// use std::{error::Error, fs, io, path::Path, process::Command};
///
/// fn main() -> Result<(), Box<dyn Error>> {
///     let builder = Builder {
///         tool: "node".into(),
///         entry: Some("app.cjs".into()),
///         argv: None,
///         manifest_path: None,
///         package: None,
///         target: None,
///         out: None,
///         dir: None,
///         sources: vec![],
///         uv: None,
///         ruby: None,
///         env: Default::default(),
///         flags: vec![],
///         script_hook: None,
///     };
///     // Keep this private directory alive until Node has exited. Its drop
///     // removes the config on error; close reports cleanup errors on success.
///     let config_dir = tempfile::tempdir()?;
///     let config_path = config_dir.path().join("sea.json");
///     let prepared = prepare_node_sea(&builder, Path::new("app"), &config_path, None)?;
///     fs::write(&config_path, &prepared.config_json)?;
///     let status = Command::new(&prepared.argv[0])
///         .args(&prepared.argv[1..])
///         .status()?;
///     if !status.success() {
///         return Err(io::Error::other("Node SEA build failed").into());
///     }
///     config_dir.close()?;
///     Ok(())
/// }
/// ```
pub fn prepare_node_sea(
    builder: &Builder,
    output: &Path,
    config_path: &Path,
    target: Option<&Target>,
) -> Result<NodeSeaPreparation, Error> {
    if builder.tool != "node" {
        return Err("Node SEA requires a node builder".into());
    }
    node_target(builder, target)?;
    let entry = builder.entry.as_ref().ok_or("builder requires entry")?;
    validate_node_paths(Path::new(entry), output, config_path)?;
    let output = output.to_str().ok_or("invalid output path")?;
    let config = config_path.to_str().ok_or("invalid config path")?;
    let config_json = serde_json::json!({
        "main": entry,
        "output": output,
        "useSnapshot": false,
        "useCodeCache": false
    })
    .to_string();
    Ok(NodeSeaPreparation {
        argv: vec!["node".into(), "--build-sea".into(), config.into()],
        config_json,
    })
}

fn validate_node_paths(entry: &Path, output: &Path, config: &Path) -> Result<(), Error> {
    let identities = [
        input_identity(entry, false)?,
        output_identity(output, false)?,
        output_identity(config, false)?,
    ];
    let paths = [entry, output, config];
    let mut present = [false; 3];
    for (index, path) in paths.iter().enumerate() {
        present[index] = match fs::metadata(path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(io("cannot inspect Node path", path, error)),
        };
    }
    for first in 0..3 {
        for second in first + 1..3 {
            if identities[first] == identities[second]
                || (present[first]
                    && present[second]
                    && same_file::is_same_file(paths[first], paths[second])
                        .map_err(|e| io("cannot compare Node paths", Path::new("path"), e))?)
            {
                return Err("Node entry, output and config must be distinct files".into());
            }
        }
    }
    Ok(())
}

fn add_javascript_target(
    argv: &mut Vec<String>,
    builder: &Builder,
    target: Option<&Target>,
) -> Result<(), Error> {
    let Some(target) = target else { return Ok(()) };
    let (name, value) = match builder.tool.as_str() {
        "bun" => ("Bun", bun_matrix_target(target)?),
        "deno" => ("Deno", deno_matrix_target(target)?),
        _ => return Ok(()),
    };
    if builder.target.is_some() {
        return Err(format!("{name} target override is unsupported for matrix artifacts").into());
    }
    let index = argv.len() - 1;
    argv.splice(index..index, ["--target".into(), value.into()]);
    Ok(())
}

fn dotnet_builder_argv(
    builder: &Builder,
    output: &Path,
    target: Option<&Target>,
) -> Result<Vec<String>, Error> {
    if builder.target.is_some() {
        return Err("dotnet target override is unsupported".into());
    }
    let host = host_targets();
    let target = target.unwrap_or(&host[0]);
    let directory = dotnet_output_dir(output)?;
    let mut args = vec!["dotnet".into(), "publish".into()];
    if let Some(project) = builder.manifest_path.as_ref().or(builder.package.as_ref()) {
        args.push(project.clone());
    }
    args.extend([
        "-c".into(),
        "Release".into(),
        "-o".into(),
        directory
            .to_str()
            .ok_or("invalid publish directory")?
            .into(),
        "--runtime".into(),
        dotnet_matrix_target(target)?.into(),
        "--self-contained".into(),
        "-p:PublishSingleFile=true".into(),
        "-p:IncludeNativeLibrariesForSelfExtract=true".into(),
        "-p:DebugType=embedded".into(),
    ]);
    Ok(args)
}

fn dotnet_output_dir(output: &Path) -> Result<PathBuf, Error> {
    let mut directory = output
        .file_name()
        .ok_or("invalid output filename")?
        .to_os_string();
    directory.push(".publish");
    Ok(output.with_file_name(directory))
}

fn executable_name(name: &std::ffi::OsStr) -> Result<std::ffi::OsString, Error> {
    let path = Path::new(name);
    if !matches!(
        (path.components().next(), path.components().nth(1)),
        (Some(std::path::Component::Normal(_)), None)
    ) {
        return Err("invalid builder executable name".into());
    }
    let mut result = name.to_os_string();
    if cfg!(windows) {
        result.push(".exe");
    }
    Ok(result)
}

#[derive(Deserialize)]
struct CargoMetadata {
    target_directory: PathBuf,
}

fn parse_cargo_target_directory(json: &str) -> Result<PathBuf, Error> {
    let metadata: CargoMetadata = serde_json::from_str(json).map_err(Error::MetadataJson)?;
    if !metadata.target_directory.is_absolute() {
        return Err(Error::Invalid(
            "cargo metadata target_directory must be absolute".into(),
        ));
    }
    Ok(metadata.target_directory)
}

fn cargo_target_directory(
    builder: &Builder,
    options: &exec::ExecutionOptions<'_>,
) -> Result<PathBuf, Error> {
    let file = tempfile::tempfile()
        .map_err(|error| io("cannot create metadata file", Path::new("metadata"), error))?;
    let stdout = file
        .try_clone()
        .map_err(|error| io("cannot access metadata file", Path::new("metadata"), error))?;
    let mut args = vec![
        "metadata".into(),
        "--format-version".into(),
        "1".into(),
        "--no-deps".into(),
    ];
    if let Some(manifest) = &builder.manifest_path {
        args.extend(["--manifest-path".into(), manifest.clone()]);
    }
    let status = exec::execute_argv_to_file("cargo", &args, options, stdout)
        .map_err(Error::MetadataProcess)?;
    if !status.success() {
        return Err(Error::MetadataStatus(std::io::Error::other(format!(
            "cargo metadata exited with {status}"
        ))));
    }
    let mut file = file;
    file.rewind()
        .map_err(|error| io("cannot read metadata file", Path::new("metadata"), error))?;
    let mut json = String::new();
    file.read_to_string(&mut json)
        .map_err(|error| io("cannot read metadata file", Path::new("metadata"), error))?;
    parse_cargo_target_directory(&json)
}

fn cargo_executable_from_messages(file: &mut fs::File) -> Result<PathBuf, Error> {
    file.rewind()
        .map_err(|error| io("cannot read cargo messages", Path::new("messages"), error))?;
    let mut messages = String::new();
    file.read_to_string(&mut messages)
        .map_err(|error| io("cannot read cargo messages", Path::new("messages"), error))?;
    let mut executable = None;
    for line in messages.lines() {
        let message: serde_json::Value = serde_json::from_str(line).map_err(Error::MetadataJson)?;
        if message["reason"] == "compiler-artifact"
            && message["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
            && let Some(path) = message["executable"].as_str()
        {
            if executable.is_some() {
                return Err("cargo build produced multiple executables".into());
            }
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err("cargo executable path must be absolute".into());
            }
            executable = Some(path);
        }
    }
    executable.ok_or_else(|| Error::Invalid("cargo build produced no executable".into()))
}

fn cargo_failure_diagnostics(file: &mut fs::File) -> std::io::Result<String> {
    file.rewind()?;
    let mut messages = String::new();
    file.read_to_string(&mut messages)?;
    let mut diagnostics = String::new();
    for line in messages.lines() {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if message["reason"] == "compiler-message"
            && message["message"]["level"] == "error"
            && let Some(summary) = message["message"]["message"].as_str()
        {
            // Do not include rendered diagnostics: they contain source excerpts and paths.
            let _ = write!(
                diagnostics,
                "\nerror: {}",
                summary.replace(['\r', '\n'], " ")
            );
        }
    }
    Ok(diagnostics)
}

// Move tool-specific output into the same temporary file used by every builder.
fn collect_builder_output(
    builder: &Builder,
    artifact: &Artifact,
    output: &Path,
    working_directory: &Path,
    target_directory: Option<&Path>,
) -> Result<(), Error> {
    let (source, missing_path) = match builder.tool.as_str() {
        "cargo" | "rust" => {
            let manifest_dir = builder.manifest_path.as_ref().map(|manifest| {
                let path = Path::new(manifest);
                let parent = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty());
                working_directory.join(parent.unwrap_or_else(|| Path::new(".")))
            });
            let name = builder
                .package
                .as_ref()
                .map(std::ffi::OsStr::new)
                .or_else(|| manifest_dir.as_ref().and_then(|dir| dir.file_name()))
                .unwrap_or_else(|| std::ffi::OsStr::new(&artifact.id))
                .to_os_string();
            let mut directory = target_directory
                .ok_or("cargo target directory is required")?
                .to_owned();
            if let Some(target) = &builder.target {
                directory.push(target);
            }
            let path = directory.join("release").join(executable_name(&name)?);
            (path.clone(), path)
        }
        "dotnet" => {
            let directory = dotnet_output_dir(output)?;
            let name = builder
                .manifest_path
                .as_ref()
                .or(builder.package.as_ref())
                .and_then(|project| Path::new(project).file_stem())
                .unwrap_or_else(|| std::ffi::OsStr::new(&artifact.id));
            executable_name(name)?;
            let mut name = name.to_os_string();
            if artifact
                .target
                .as_ref()
                .map_or(cfg!(windows), |target| target.os == "windows")
            {
                name.push(".exe");
            }
            let path = directory.join(name);
            for entry in fs::read_dir(&directory)
                .map_err(|error| io("cannot inspect publish directory", &directory, error))?
            {
                let entry = entry
                    .map_err(|error| io("cannot inspect publish directory", &directory, error))?;
                if entry.path() != path {
                    return Err("dotnet publish produced companion files; single-file artifact cannot include them".into());
                }
            }
            (path.clone(), path)
        }
        _ => (output.to_owned(), output.to_owned()),
    };
    let metadata = fs::metadata(&source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::MissingOutput {
                tool: builder.tool.clone(),
                name: safe_name(&missing_path),
                path: missing_path,
                source: error,
            }
        } else {
            io("cannot inspect builder output", &source, error)
        }
    })?;
    if !metadata.is_file() {
        return Err(Error::Invalid(format!(
            "builder {} output is not a file: {}",
            builder.tool,
            safe_name(&source)
        )));
    }
    if source != output {
        fs::copy(&source, output)
            .map_err(|error| io("cannot copy builder output", &source, error))?;
    }
    Ok(())
}
fn add_go_environment(
    builder: &Builder,
    artifact: &Artifact,
    env: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    if builder.tool == "go"
        && let Some(target) = &artifact.target
    {
        let os = if target.os == "macos" {
            "darwin"
        } else {
            &target.os
        };
        let arch = match arch::CanonicalArch::parse(&target.arch) {
            Some(arch::CanonicalArch::Amd64) => "amd64",
            Some(arch::CanonicalArch::Arm64) => "arm64",
            Some(arch::CanonicalArch::X86) => "386",
            Some(arch::CanonicalArch::Arm) => "arm",
            Some(arch::CanonicalArch::Riscv64) => "riscv64",
            _ => return Err("unsupported Go target architecture".into()),
        };
        env.insert("GOOS".into(), os.into());
        env.insert("GOARCH".into(), arch.into());
        env.insert("CGO_ENABLED".into(), "0".into());
    }
    Ok(())
}
fn builder_environment(builder: &Builder, artifact: &Artifact) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = [
        "PATH",
        "HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "DENO_DIR",
        "DENORT_BIN",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "USERPROFILE",
    ]
    .into_iter()
    .filter_map(|name| std::env::var(name).ok().map(|value| (name.into(), value)))
    .collect();
    if builder.tool == "cc"
        && artifact.target.is_some()
        && let Ok(tmpdir) = std::env::var("TMPDIR")
    {
        env.insert("TMPDIR".into(), tmpdir);
    }
    for (k, v) in &builder.env {
        env.insert(k.clone(), v.clone());
    }
    env
}

fn run_builder(
    builder: &Builder,
    artifact: &Artifact,
    argv: &mut Vec<String>,
    output: &Path,
    options: &exec::ExecutionOptions<'_>,
) -> Result<(), Error> {
    if builder.tool == "zig"
        && let Some(target) = &artifact.target
    {
        // Zig's target is a per-module option, so it must precede the entry.
        let entry_index = argv.len().checked_sub(1).ok_or("missing Zig entry")?;
        argv.splice(
            entry_index..entry_index,
            ["-target".into(), zig_matrix_target(target)?.into()],
        );
    }
    let cargo_matrix = is_cargo_tool(&builder.tool) && artifact.target.is_some();
    let mut cargo_messages =
        if cargo_matrix {
            cargo_target_directory(builder, options)?;
            argv.extend([
                "--target".into(),
                cargo_matrix_target(artifact.target.as_ref().ok_or("missing target")?)?.into(),
                "--message-format=json".into(),
            ]);
            Some(tempfile::tempfile().map_err(|error| {
                io("cannot create cargo messages", Path::new("messages"), error)
            })?)
        } else {
            None
        };
    let status = if let Some(file) = &cargo_messages {
        let stdout = file
            .try_clone()
            .map_err(|error| io("cannot access cargo messages", Path::new("messages"), error))?;
        exec::execute_argv_to_file(&argv[0], &argv[1..], options, stdout)
    } else {
        exec::execute_argv(&argv[0], &argv[1..], options)
    }
    .map_err(Error::Process)?;
    if !status.success() {
        if let Some(file) = &mut cargo_messages {
            return Err(Error::CargoBuild {
                diagnostics: cargo_failure_diagnostics(file).unwrap_or_default(),
                source: CargoBuildFailure { status },
            });
        }
        return Err(format!("builder {} failed", builder.tool).into());
    }
    let cwd = std::env::current_dir()
        .map_err(|error| io("cannot inspect working directory", Path::new("."), error))?;
    let target_directory = if is_cargo_tool(&builder.tool) && !cargo_matrix {
        Some(cargo_target_directory(builder, options)?)
    } else {
        None
    };
    if let Some(file) = &mut cargo_messages {
        let source = cargo_executable_from_messages(file)?;
        if !fs::metadata(&source)
            .map_err(|error| io("cannot inspect builder output", &source, error))?
            .is_file()
        {
            return Err("cargo executable is not a file".into());
        }
        fs::copy(&source, output)
            .map_err(|error| io("cannot copy builder output", &source, error))?;
    } else {
        collect_builder_output(builder, artifact, output, &cwd, target_directory.as_deref())?;
    }
    Ok(())
}

fn run_uv_builder(
    builder: &Builder,
    artifact: &Artifact,
    output: &Path,
    scratch: &Path,
) -> Result<(), Error> {
    let entry = uv_inputs(builder, artifact.target.as_ref())?;
    let uv = builder
        .uv
        .as_ref()
        .ok_or("uv builder requires uv settings")?;
    let project = fs::canonicalize(&uv.project)
        .map_err(|e| io("cannot inspect uv project", Path::new("project"), e))?;
    let entry = fs::canonicalize(entry)
        .map_err(|e| io("cannot inspect uv entry", Path::new("entry"), e))?;
    ensure_uv_entry_inside_project(&project, &entry)?;
    let dist = scratch.join("uv-dist");
    let work = scratch.join("uv-work");
    let spec = scratch.join("uv-spec");
    fs::create_dir(&spec).map_err(|e| io("cannot create uv scratch", Path::new("scratch"), e))?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut command = std::process::Command::new(&uv.executable);
    command
        .args([
            "run",
            "--offline",
            "--no-python-downloads",
            "--no-project",
            "--no-sync",
            "--no-config",
            "--python",
        ])
        .arg(&uv.python)
        .arg("--")
        .arg(&uv.python)
        .args([
            "-m",
            "PyInstaller",
            "--noconfirm",
            "--onefile",
            "--name",
            "vpack-uv-artifact",
            "--distpath",
        ])
        .arg(&dist)
        .arg("--workpath")
        .arg(&work)
        .arg("--specpath")
        .arg(&spec)
        .arg(&entry)
        .current_dir(&project)
        .env_clear()
        .env("PATH", path)
        .env("HOME", scratch)
        .env("TMPDIR", scratch)
        .env("UV_CACHE_DIR", scratch.join("uv-cache"))
        .env("PYINSTALLER_CONFIG_DIR", scratch.join("pyinstaller-cache"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(std::process::Stdio::null());
    execute_uv_command(&mut command)?;
    let built = dist.join("vpack-uv-artifact");
    if !fs::metadata(&built).is_ok_and(|metadata| metadata.is_file()) {
        return Err("uv builder did not produce an executable file".into());
    }
    fs::copy(built, output).map_err(|e| io("cannot copy uv output", Path::new("output"), e))?;
    Ok(())
}

fn ensure_uv_entry_inside_project(project: &Path, entry: &Path) -> Result<(), Error> {
    let project = fs::canonicalize(project)
        .map_err(|e| io("cannot inspect uv project", Path::new("project"), e))?;
    let entry = fs::canonicalize(entry)
        .map_err(|e| io("cannot inspect uv entry", Path::new("entry"), e))?;
    if canonical_identity(&entry).starts_with(canonical_identity(&project)) && entry.is_file() {
        Ok(())
    } else {
        Err("uv entry must be a file inside the project".into())
    }
}

fn ensure_output_outside_uv_projects(dest: &Path, uv_projects: &[PathBuf]) -> Result<(), Error> {
    let resolved = output_identity(dest, false)?;
    if uv_projects
        .iter()
        .any(|project| resolved.starts_with(project))
    {
        Err("planned output is inside an active uv project".into())
    } else {
        Ok(())
    }
}

fn execute_uv_command(command: &mut std::process::Command) -> Result<(), Error> {
    let capture = std::env::var_os("VPACK_UV_DIAGNOSTICS").is_some_and(|v| v == "1");
    if capture {
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
    } else {
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    }
    let mut child = command.spawn().map_err(Error::UvSpawn)?;
    let (status, diagnostics, capture_incomplete) = if capture {
        capture_uv_child(&mut child)?
    } else {
        (child.wait().map_err(Error::UvSpawn)?, None, false)
    };
    if !status.success() {
        return Err(Error::UvFailed {
            status,
            diagnostics,
            capture_incomplete,
        });
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn capture_uv_child(
    child: &mut std::process::Child,
) -> Result<(std::process::ExitStatus, Option<Vec<u8>>, bool), Error> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let setup = (|| -> std::io::Result<()> {
        let stdout = stdout
            .as_ref()
            .ok_or_else(|| std::io::Error::other("missing uv output pipe"))?;
        let stderr = stderr
            .as_ref()
            .ok_or_else(|| std::io::Error::other("missing uv error pipe"))?;
        for pipe in [
            stdout as &dyn std::os::fd::AsFd,
            stderr as &dyn std::os::fd::AsFd,
        ] {
            let flags = fcntl_getfl(pipe.as_fd()).map_err(std::io::Error::from)?;
            fcntl_setfl(pipe.as_fd(), flags | OFlags::NONBLOCK).map_err(std::io::Error::from)?;
        }
        Ok(())
    })();
    if let Err(error) = setup {
        drop(stdout);
        drop(stderr);
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::UvSpawn(error));
    }
    let mut bytes = Vec::with_capacity(65536);
    let mut incomplete = false;
    let mut exited = None;
    let mut deadline = None;
    loop {
        let mut progress = drain_uv_pipe(&mut stdout, &mut bytes, &mut incomplete);
        progress |= drain_uv_pipe(&mut stderr, &mut bytes, &mut incomplete);
        if exited.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exited = Some(status);
                    deadline =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(100));
                }
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::UvSpawn(error));
                }
            }
        }
        if let Some(status) = exited {
            if stdout.is_none() && stderr.is_none() {
                return Ok((status, Some(bytes), incomplete));
            }
            if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
                return Ok((status, Some(bytes), true));
            }
        }
        if !progress {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn capture_uv_child(
    child: &mut std::process::Child,
) -> Result<(std::process::ExitStatus, Option<Vec<u8>>, bool), Error> {
    let _ = child.kill();
    let _ = child.wait();
    Err("uv diagnostics require Linux".into())
}

// Nonblocking, fair reads keep both pipes draining while the direct child runs.
#[cfg(target_os = "linux")]
fn drain_uv_pipe<T: std::io::Read>(
    pipe: &mut Option<T>,
    bytes: &mut Vec<u8>,
    incomplete: &mut bool,
) -> bool {
    let mut buffer = [0_u8; 4096];
    let Some(reader) = pipe.as_mut() else {
        return false;
    };
    match reader.read(&mut buffer) {
        Ok(0) => {
            *pipe = None;
            false
        }
        Ok(count) => {
            let keep = count.min(65536 - bytes.len());
            bytes.extend_from_slice(&buffer[..keep]);
            *incomplete |= keep != count;
            true
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) =>
        {
            false
        }
        Err(_) => {
            *incomplete = true;
            *pipe = None;
            false
        }
    }
}

/// Builds missing artifacts; existing files are rebuilt only when explicitly requested.
///
/// Safety requires a trusted project and builders, with no concurrent filesystem mutation.
/// Output validation is not a sandbox or a defense against malicious builders.
/// When a uv build is active, the system temporary root must resolve outside every
/// active uv project; this relies on a trusted filesystem without concurrent mutation.
/// C matrix builders inherit `TMPDIR`, when set, for compiler temporary files;
/// other builders do not inherit it.
/// `VPACK_UV_DIAGNOSTICS=1` retains at most 64 KiB combined from tool output;
/// one reader uses an additional 4 KiB scratch buffer. The retained
/// output is available on failure through [`Error::uv_diagnostics`].
///
/// Every existing component of each output path must be a regular directory
/// or file; symlinks and Windows reparse points are rejected before
/// canonicalization or any builder runs.
///
/// # Errors
/// Returns an error if building fails or no build is configured.
#[allow(clippy::too_many_lines)]
pub fn build(plan: &Plan) -> Result<(), Error> {
    build_with_outputs(plan).map(|_| ())
}

/// Builds missing artifacts and returns only artifact paths written in this call.
///
/// Existing prebuilt artifacts reused by the plan are not included.
///
/// # Errors
/// Returns an error if validation or any configured build fails.
#[allow(clippy::too_many_lines)]
pub fn build_with_outputs(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    validate_outputs(plan, false)?;
    if plan.artifacts.iter().any(|a| a.matrix) {
        return Err("matrix must be expanded by loading the config".into());
    }
    run_js_lifecycle_hook(plan, "before_build")?;
    if let Some(hooks) = &plan.hooks {
        pro::run_command_hooks(&hooks.before, plan)?;
    }
    let temp_root = validated_build_temp_root(plan)?;
    let mut built_outputs = Vec::new();
    for artifact in &plan.artifacts {
        match fs::metadata(&artifact.path) {
            Ok(metadata) if metadata.is_file() && !artifact.rebuild => {
                continue;
            }
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => {
                return Err(Error::Invalid(format!(
                    "artifact is not a file: {}",
                    safe_name(&artifact.path)
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io("cannot inspect artifact", &artifact.path, error)),
        }
        let builder = artifact.build.as_ref().ok_or_else(|| {
            Error::Invalid(format!(
                "missing artifact and builder: {}",
                safe_name(&artifact.path)
            ))
        })?;
        let temp = build_tempdir(temp_root.as_deref()).map_err(|e| {
            io(
                "cannot create build directory",
                Path::new("temporary directory"),
                e,
            )
        })?;
        let output = temp
            .path()
            .join(artifact.path.file_name().ok_or("invalid artifact path")?);
        if builder.tool == "script" {
            let hook_id = builder
                .script_hook
                .as_deref()
                .unwrap_or(artifact.id.as_str());
            js_config::run_artifact_builder(plan, artifact, hook_id, &output)?;
            if !output.is_file() {
                return Err(Error::MissingOutput {
                    tool: "script".into(),
                    name: safe_name(&artifact.path),
                    path: artifact.path.clone(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "custom script builder did not write output file",
                    ),
                });
            }
            if let Some(parent) = artifact.path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| io("cannot create artifact directory", parent, e))?;
            }
            fs::copy(&output, &artifact.path)
                .map_err(|e| io("cannot save built artifact", &artifact.path, e))?;
            built_outputs.push(artifact.path.clone());
            continue;
        }
        if builder.tool == "ruby" && ruby::mode(builder)? == "wrapper" {
            ruby::write_wrapper(builder, &output)?;
            if let Some(parent) = artifact.path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| io("cannot create artifact directory", parent, e))?;
            }
            fs::copy(&output, &artifact.path)
                .map_err(|e| io("cannot save built artifact", &artifact.path, e))?;
            built_outputs.push(artifact.path.clone());
            continue;
        }
        if builder.tool == "uv" {
            let scratch = build_tempdir(temp_root.as_deref())
                .map_err(|e| io("cannot create uv scratch", Path::new("scratch"), e))?;
            run_uv_builder(builder, artifact, &output, scratch.path())?;
            if let Some(parent) = artifact.path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| io("cannot create artifact directory", parent, e))?;
            }
            fs::copy(&output, &artifact.path)
                .map_err(|e| io("cannot save built artifact", &artifact.path, e))?;
            built_outputs.push(artifact.path.clone());
            continue;
        }
        let node_config_dir = if builder.tool == "node" {
            Some(build_tempdir(temp_root.as_deref()).map_err(|e| {
                io(
                    "cannot create Node config directory",
                    Path::new("config"),
                    e,
                )
            })?)
        } else {
            None
        };
        let mut argv = if let Some(dir) = &node_config_dir {
            let config = dir.path().join("config.json");
            let preparation =
                prepare_node_sea(builder, &output, &config, artifact.target.as_ref())?;
            fs::write(&config, preparation.config_json)
                .map_err(|e| io("cannot write Node config", Path::new("config"), e))?;
            preparation.argv
        } else {
            builder_argv_for_target(builder, &output, artifact.target.as_ref())?
        };
        if builder.tool == "command" {
            for arg in &mut argv {
                if arg == &artifact.path.to_string_lossy() || arg == "{out}" {
                    *arg = output.to_string_lossy().into_owned();
                }
            }
        }
        let mut env = builder_environment(builder, artifact);
        add_go_environment(builder, artifact, &mut env)?;
        let options = exec::ExecutionOptions {
            working_directory: Path::new("."),
            environment: &env,
        };
        run_builder(builder, artifact, &mut argv, &output, &options)?;
        if let Some(parent) = artifact.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| io("cannot create artifact directory", parent, e))?;
        }
        fs::copy(&output, &artifact.path)
            .map_err(|e| io("cannot save built artifact", &artifact.path, e))?;
        built_outputs.push(artifact.path.clone());
    }
    if !plan.universal_binaries.is_empty() {
        let artifact_map: HashMap<_, _> =
            plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
        for ub in &plan.universal_binaries {
            let inputs: Vec<PathBuf> = ub
                .artifacts
                .iter()
                .map(|id| {
                    artifact_map
                        .get(id.as_str())
                        .map(|a| a.path.clone())
                        .ok_or_else(|| Error::Invalid(format!("unknown universal artifact {id}")))
                })
                .collect::<Result<_, _>>()?;
            universal::assemble(&inputs, &ub.output)?;
            built_outputs.push(ub.output.clone());
        }
    }
    run_js_lifecycle_hook(plan, "after_build")?;
    Ok(built_outputs)
}

fn run_js_lifecycle_hook(plan: &Plan, hook_name: &str) -> Result<(), Error> {
    if let Some(ref script_path) = plan.source_script
        && plan.js_hooks.iter().any(|h| h == hook_name)
    {
        let _ = js_config::run_hook(script_path, hook_name, plan, &LoadOptions::default())?;
    }
    Ok(())
}
fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    let file_type = metadata.file_type();
    #[cfg(not(windows))]
    {
        file_type.is_symlink()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, MetadataExt};
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        file_type.is_symlink()
            || file_type.is_symlink_dir()
            || file_type.is_symlink_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}

fn is_macos_sealed_root_symlink(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        matches!(path.to_str(), Some("/var" | "/tmp" | "/etc"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

// Inspect each existing component before any canonicalization or builder runs.
fn reject_symlink_output_components(absolute: &Path) -> Result<(), Error> {
    use std::path::Component;
    let components: Vec<_> = absolute.components().collect();
    let mut prefix = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => prefix.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !prefix.pop() {
                    return Err("cannot resolve output path".into());
                }
            }
            Component::Normal(name) => {
                prefix.push(name);
                match fs::symlink_metadata(&prefix) {
                    Ok(metadata) => {
                        if is_symlink_or_reparse(&metadata)
                            && !is_macos_sealed_root_symlink(&prefix)
                        {
                            return Err("symlink in output path is unsupported".into());
                        }
                        if index + 1 < components.len() {
                            let is_dir = if is_macos_sealed_root_symlink(&prefix) {
                                fs::metadata(&prefix)
                                    .map_err(|error| {
                                        io("cannot inspect output path", &prefix, error)
                                    })?
                                    .is_dir()
                            } else {
                                metadata.is_dir()
                            };
                            if !is_dir {
                                return Err("output path crosses a non-directory".into());
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => return Err(io("cannot inspect output path", &prefix, error)),
                }
            }
        }
    }
    Ok(())
}

fn output_identity(path: &Path, matrix: bool) -> Result<PathBuf, Error> {
    use std::path::Component;
    if !matrix {
        return legacy_output_identity(path);
    }
    if path.components().any(|c| c == Component::ParentDir) {
        return Err("parent components in output paths are unsupported".into());
    }
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| io("cannot inspect working directory", Path::new("."), e))?
            .join(path)
    };
    for ancestor in absolute.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata)
                if is_symlink_or_reparse(&metadata) && !is_macos_sealed_root_symlink(ancestor) =>
            {
                return Err("symlink in output path is unsupported".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io("cannot inspect output path", ancestor, error)),
        }
    }
    let mut ancestor = absolute.as_path();
    let mut tail = Vec::new();
    while !ancestor.exists() {
        tail.push(
            ancestor
                .file_name()
                .ok_or("invalid output path")?
                .to_os_string(),
        );
        ancestor = ancestor.parent().ok_or("invalid output path")?;
    }
    let mut resolved =
        fs::canonicalize(ancestor).map_err(|e| io("cannot inspect output path", ancestor, e))?;
    for component in tail.iter().rev() {
        resolved.push(component);
    }
    #[cfg(windows)]
    {
        case_fold_output_identity(&resolved, tail.len())
    }
    #[cfg(not(windows))]
    Ok(resolved)
}

pub(crate) fn canonical_identity(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Component;
        let mut folded = PathBuf::new();
        for component in path.components() {
            match component {
                Component::Prefix(prefix) => {
                    folded.push(fold_windows_component(prefix.as_os_str()));
                }
                Component::Normal(name) => {
                    folded.push(fold_windows_component(name));
                }
                Component::RootDir | Component::CurDir | Component::ParentDir => {
                    folded.push(component.as_os_str());
                }
            }
        }
        folded
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

#[cfg(windows)]
fn fold_windows_component(name: &std::ffi::OsStr) -> std::ffi::OsString {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let folded: Vec<u16> = name
        .encode_wide()
        .map(|unit| {
            if (u16::from(b'a')..=u16::from(b'z')).contains(&unit) {
                unit - 32
            } else {
                unit
            }
        })
        .collect();
    std::ffi::OsString::from_wide(&folded)
}

#[cfg(windows)]
fn case_fold_output_identity(path: &Path, unresolved_components: usize) -> Result<PathBuf, Error> {
    use std::path::Component;

    let mut folded = PathBuf::new();
    let components = path.components().collect::<Vec<_>>();
    let unresolved_start = components.len().saturating_sub(unresolved_components);
    for (index, component) in components.into_iter().enumerate() {
        match component {
            Component::Prefix(prefix) => {
                folded.push(fold_windows_component(prefix.as_os_str()));
            }
            Component::Normal(name) => {
                if index >= unresolved_start {
                    let name = name
                        .to_str()
                        .filter(|name| name.is_ascii())
                        .ok_or("non-ASCII characters in Windows output paths are unsupported")?;
                    folded.push(name.to_ascii_uppercase());
                } else {
                    folded.push(fold_windows_component(name));
                }
            }
            Component::RootDir | Component::CurDir | Component::ParentDir => {
                folded.push(component.as_os_str());
            }
        }
    }
    Ok(folded)
}

// Resolve once before any builder runs, and use that same root for every build
// temporary directory. Like output validation, this is not race-resistant.
fn validated_build_temp_root(plan: &Plan) -> Result<Option<PathBuf>, Error> {
    let mut projects = Vec::new();
    for artifact in &plan.artifacts {
        if (artifact.rebuild || !artifact.path.exists())
            && let Some(builder) = &artifact.build
            && builder.tool == "uv"
        {
            let uv = builder
                .uv
                .as_ref()
                .ok_or("uv builder requires uv settings")?;
            projects.push(canonical_identity(&fs::canonicalize(&uv.project).map_err(
                |e| io("cannot inspect uv project", Path::new("project"), e),
            )?));
        }
    }
    if projects.is_empty() {
        return Ok(None);
    }
    let root = fs::canonicalize(std::env::temp_dir()).map_err(|e| {
        io(
            "cannot inspect temporary directory",
            Path::new("temporary directory"),
            e,
        )
    })?;
    if projects
        .iter()
        .any(|project| canonical_identity(&root).starts_with(project))
    {
        return Err("temporary directory is inside an active uv project".into());
    }
    Ok(Some(root))
}

fn build_tempdir(root: Option<&Path>) -> std::io::Result<tempfile::TempDir> {
    match root {
        Some(root) => tempfile::tempdir_in(root),
        None => tempfile::tempdir(),
    }
}

// Resolve existing ancestors before handling `..`. Symlinked or reparse-point
// components are rejected before canonicalization so no builder writes through
// an ancestor that redirects outside the planned output path.
fn legacy_output_identity(path: &Path) -> Result<PathBuf, Error> {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| io("cannot inspect working directory", Path::new("."), e))?
            .join(path)
    };
    reject_symlink_output_components(&absolute)?;
    let mut resolved = PathBuf::new();
    #[cfg(windows)]
    let mut unresolved_components = 0usize;
    for component in absolute.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => resolved.push(component),
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolved.pop() {
                    return Err("cannot resolve output path".into());
                }
                #[cfg(windows)]
                {
                    unresolved_components = unresolved_components.saturating_sub(1);
                }
            }
            Component::Normal(name) => {
                resolved.push(name);
                match fs::symlink_metadata(&resolved) {
                    Ok(_) => {
                        resolved = fs::canonicalize(&resolved)
                            .map_err(|e| io("cannot inspect output path", &resolved, e))?;
                        #[cfg(windows)]
                        {
                            unresolved_components = 0;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        #[cfg(windows)]
                        {
                            unresolved_components += 1;
                        }
                    }
                    Err(error) => return Err(io("cannot inspect output path", &resolved, error)),
                }
            }
        }
    }
    #[cfg(windows)]
    {
        case_fold_output_identity(&resolved, unresolved_components)
    }
    #[cfg(not(windows))]
    Ok(resolved)
}

// Refuse to truncate an existing file that could share storage with another path.
fn validate_writable_file(path: &Path) -> Result<(), Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io("cannot inspect output path", path, error)),
    };
    if !metadata.is_file() {
        return Err("existing output is not a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err("existing output has multiple hard links".into());
        }
    }
    // Non-Unix non-matrix execution retains the legacy overwrite behavior.
    Ok(())
}

fn has_matrix(plan: &Plan) -> bool {
    plan.artifacts
        .iter()
        .any(|artifact| artifact.matrix || artifact.target.is_some())
        || plan.packages.iter().any(|package| package.target.is_some())
}

fn validate_outputs(plan: &Plan, package_preflight: bool) -> Result<(), Error> {
    validate(plan)?;
    validate_debian_packages(plan)?;
    validate_rpm_packages(plan)?;
    validate_pacman_packages(plan)?;
    validate_npm_packages(plan)?;
    if package_preflight {
        nuget::validate_packages(plan)?;
    }
    scoop::validate_packages(plan)?;
    winget::validate_packages(plan)?;
    brew::validate_packages(plan)?;
    binstall::validate_packages(plan)?;
    remote_installer::validate_packages(plan)?;
    if package_preflight {
        nuget::validate_writes(plan)?;
    }
    validate_output_paths(plan, package_preflight)?;
    validate_release_output_paths(plan)?;
    validate_builder_write_destinations(plan, package_preflight)
}

fn validate_npm_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "npm" {
            if package.npm.is_some() {
                return Err("npm metadata requires npm format".into());
            }
            continue;
        }
        let metadata = package.npm.as_ref().ok_or("npm requires metadata")?;
        if package.artifacts.len() != 1 {
            return Err("npm requires exactly one non-matrix artifact".into());
        }
        let artifact = plan
            .artifacts
            .iter()
            .find(|a| a.id == package.artifacts[0])
            .ok_or("unknown artifact")?;
        if let Some(target) = &package.target {
            let (os, cpu) = npm_target(target)?;
            if artifact.target.as_ref() != Some(target) || metadata.os != os || metadata.cpu != cpu
            {
                return Err("npm matrix target mismatch".into());
            }
            check_npm_assertion(&artifact.npm_platforms, target, os, cpu)?;
            check_npm_assertion(&metadata.platforms, target, os, cpu)?;
        } else if artifact.matrix || artifact.target.is_some() {
            return Err("npm artifact target mismatch".into());
        } else if metadata.os != "linux" || metadata.cpu != "x64" {
            return Err("unsupported non-matrix npm executable platform".into());
        } else if artifact.npm_os.as_deref() != Some(&metadata.os)
            || artifact.npm_cpu.as_deref() != Some(&metadata.cpu)
        {
            return Err("npm artifact platform assertion missing or mismatched".into());
        }
        npm::validate(&plan.project.name, &plan.project.version, metadata)?;
        if !artifact.rebuild && artifact.path.exists() {
            npm::validate_file(&artifact.path)?;
        }
    }
    Ok(())
}

// Inputs for builds that will actually run must survive every planned write.
fn validate_builder_write_destinations(plan: &Plan, package_preflight: bool) -> Result<(), Error> {
    let mut entries = Vec::new();
    let mut writes = Vec::new();
    let mut uv_projects = Vec::new();
    for artifact in &plan.artifacts {
        if artifact.rebuild || !artifact.path.exists() {
            writes.push(artifact.path.clone());
            if let Some(builder) = &artifact.build
                && builder.tool == "node"
            {
                entries.push((
                    PathBuf::from(builder.entry.as_ref().ok_or("builder requires entry")?),
                    "Node entry aliases a writable output destination",
                ));
            }
            if let Some(builder) = &artifact.build
                && builder.tool == "uv"
            {
                let uv = builder
                    .uv
                    .as_ref()
                    .ok_or("uv builder requires uv settings")?;
                uv_projects
                    .push(canonical_identity(&fs::canonicalize(&uv.project).map_err(
                        |e| io("cannot inspect uv project", Path::new("project"), e),
                    )?));
                entries.push((
                    uv_inputs(builder, artifact.target.as_ref())?,
                    "uv entry aliases a writable output destination",
                ));
            }
            if let Some(builder) = &artifact.build
                && builder.tool == "cc"
                && artifact.target.is_some()
            {
                entries.extend(builder.sources.iter().map(|source| {
                    (
                        PathBuf::from(source),
                        "C source aliases a writable output destination",
                    )
                }));
            }
        }
    }
    if entries.is_empty() {
        return Ok(());
    }
    for package in &plan.packages {
        if !package_preflight && package.format == "nuget" {
            continue;
        }
        writes.push(plan.dist.join(package_filename(plan, package)?));
        if package.format.starts_with("install.") {
            for id in &package.artifacts {
                let artifact = plan
                    .artifacts
                    .iter()
                    .find(|artifact| &artifact.id == id)
                    .ok_or("unknown package artifact")?;
                let dest = plan.dist.join(
                    artifact
                        .path
                        .file_name()
                        .ok_or("invalid artifact filename")?,
                );
                if output_identity(&dest, false)? != input_identity(&artifact.path, false)? {
                    writes.push(dest);
                }
            }
        }
    }
    for algorithm in &plan.checksum.algorithms {
        writes.push(plan.dist.join(checksum_filename(plan, algorithm)?));
    }
    for dest in &writes {
        if !uv_projects.is_empty() {
            ensure_output_outside_uv_projects(dest, &uv_projects)?;
            // An external hard link can alias any project source. Refuse all
            // existing multiply-linked writable files without traversing inputs.
            validate_writable_file(dest)?;
        }
    }
    for (entry, message) in entries {
        let identity = input_identity(&entry, false)?;
        for dest in &writes {
            if identity == output_identity(dest, false)? || existing_same_file(&entry, dest)? {
                return Err(message.into());
            }
        }
    }
    Ok(())
}

fn existing_same_file(first: &Path, second: &Path) -> Result<bool, Error> {
    for path in [first, second] {
        match fs::metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io("cannot inspect Node path", Path::new("path"), error)),
        }
    }
    same_file::is_same_file(first, second)
        .map_err(|error| io("cannot compare Node paths", Path::new("path"), error))
}

fn validate_rpm_packages(plan: &Plan) -> Result<(), Error> {
    let artifacts: HashMap<_, _> = plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    for package in &plan.packages {
        if package.format != "rpm" {
            if package.rpm.is_some() {
                return Err("rpm metadata requires rpm format".into());
            }
            continue;
        }
        let rpm = package.rpm.as_ref().ok_or("rpm requires metadata")?;
        if let Some(target) = &package.target {
            let architecture = rpm_target_architecture(target)?;
            check_rpm_assertion(&rpm.architectures, target, architecture, "package")?;
            if rpm.architecture != architecture {
                return Err("rpm matrix package architecture mismatched".into());
            }
        }
        let mut paths = Vec::new();
        for id in &package.artifacts {
            let artifact = artifacts.get(id.as_str()).ok_or("unknown artifact")?;
            let assertion = if let Some(target) = &package.target {
                if artifact.target.is_some() {
                    let owner = format!("artifact {}", diagnostic_identifier(id));
                    check_rpm_assertion(
                        &artifact.rpm_architectures,
                        target,
                        &rpm.architecture,
                        &owner,
                    )?;
                    if artifact
                        .rpm_architecture
                        .as_deref()
                        .is_some_and(|value| value != rpm.architecture)
                    {
                        return Err(format!("rpm matrix {owner} legacy architecture mismatched for target {}-{}; expected {}", target.os, target.arch, rpm.architecture).into());
                    }
                    lookup_target_map(&artifact.rpm_architectures, target).map(String::as_str)
                } else if artifact.rpm_target_neutral
                    && artifact.rpm_architecture.as_deref() == Some("noarch")
                {
                    Some(rpm.architecture.as_str())
                } else {
                    return Err(neutral_rpm_error(id));
                }
            } else {
                artifact.rpm_architecture.as_deref()
            };
            if assertion != Some(rpm.architecture.as_str()) {
                return Err("rpm artifact architecture missing or mismatched".into());
            }
            paths.push(artifact.path.clone());
        }
        vaelpack_archive::rpm::validate(
            &vaelpack_archive::rpm::Metadata {
                name: &plan.project.name,
                version: &plan.project.version,
                architecture: &rpm.architecture,
                release: &rpm.release,
                license: &rpm.license,
                summary: &rpm.summary,
                requires: &rpm.requires,
            },
            &paths,
        )?;
    }
    Ok(())
}

fn validate_pacman_packages(plan: &Plan) -> Result<(), Error> {
    let artifacts: HashMap<_, _> = plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    for package in &plan.packages {
        if package.format != "pacman" {
            if package.pacman.is_some() {
                return Err("pacman metadata requires pacman format".into());
            }
            continue;
        }
        let pacman = package.pacman.as_ref().ok_or("pacman requires metadata")?;
        if let Some(target) = &package.target {
            let architecture = pacman_target_architecture(target)?;
            check_pacman_assertion(&pacman.architectures, target, architecture, "package")?;
            if pacman.architecture != architecture {
                return Err("pacman matrix package architecture mismatched".into());
            }
        }
        let mut paths = Vec::new();
        for id in &package.artifacts {
            let artifact = artifacts.get(id.as_str()).ok_or("unknown artifact")?;
            let assertion = if let Some(target) = &package.target {
                if artifact.target.is_some() {
                    let owner = format!("artifact {}", diagnostic_identifier(id));
                    check_pacman_assertion(
                        &artifact.pacman_architectures,
                        target,
                        &pacman.architecture,
                        &owner,
                    )?;
                    if artifact
                        .pacman_architecture
                        .as_deref()
                        .is_some_and(|value| value != pacman.architecture)
                    {
                        return Err(format!("pacman matrix {owner} legacy architecture mismatched for target {}-{}; expected {}", target.os, target.arch, pacman.architecture).into());
                    }
                    lookup_target_map(&artifact.pacman_architectures, target).map(String::as_str)
                } else if artifact.pacman_target_neutral
                    && artifact.pacman_architecture.as_deref() == Some("any")
                {
                    Some(pacman.architecture.as_str())
                } else {
                    return Err(neutral_pacman_error(id));
                }
            } else {
                artifact.pacman_architecture.as_deref()
            };
            if assertion != Some(pacman.architecture.as_str()) {
                return Err("pacman artifact architecture missing or mismatched".into());
            }
            paths.push(artifact.path.clone());
        }
        pacman::validate(&plan.project.name, &plan.project.version, pacman, &paths)?;
    }
    Ok(())
}

fn validate_debian_packages(plan: &Plan) -> Result<(), Error> {
    let artifacts: HashMap<_, _> = plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    for package in &plan.packages {
        if package.format != "deb" {
            if package.deb.is_some() {
                return Err("deb metadata requires deb format".into());
            }
            continue;
        }
        let deb = package.deb.as_ref().ok_or("deb requires metadata")?;
        if let Some(target) = &package.target {
            let architecture = deb_target_architecture(target)?;
            check_deb_assertion(plan, &deb.architectures, target, architecture, "package")?;
            if deb.architecture != architecture {
                return Err(format!("deb matrix package legacy architecture mismatched for target {}-{}; expected {architecture}", target.os, plan.display_arch(&target.arch)).into());
            }
        }
        let mut paths = Vec::new();
        for id in &package.artifacts {
            let artifact = artifacts.get(id.as_str()).ok_or("unknown artifact")?;
            let assertion = if let Some(target) = &package.target {
                if artifact.target.is_some() {
                    let owner = format!("artifact {}", diagnostic_identifier(id));
                    check_deb_assertion(
                        plan,
                        &artifact.deb_architectures,
                        target,
                        &deb.architecture,
                        &owner,
                    )?;
                    if artifact
                        .deb_architecture
                        .as_deref()
                        .is_some_and(|value| value != deb.architecture)
                    {
                        return Err(format!("deb matrix {owner} legacy architecture mismatched for target {}-{}; expected {}", target.os, plan.display_arch(&target.arch), deb.architecture).into());
                    }
                    lookup_target_map(&artifact.deb_architectures, target).map(String::as_str)
                } else if artifact.deb_target_neutral
                    && artifact.deb_architecture.as_deref() == Some("all")
                {
                    Some(deb.architecture.as_str())
                } else {
                    return Err(neutral_deb_error(id));
                }
            } else {
                artifact.deb_architecture.as_deref()
            };
            if assertion != Some(deb.architecture.as_str()) {
                return Err("deb artifact architecture missing or mismatched".into());
            }
            paths.push(artifact.path.clone());
        }
        vaelpack_archive::deb::validate(
            &vaelpack_archive::deb::Metadata {
                name: &plan.project.name,
                version: &plan.project.version,
                architecture: &deb.architecture,
                maintainer: &deb.maintainer,
                description: &deb.description,
            },
            &paths,
        )?;
    }
    Ok(())
}

fn input_identity(path: &Path, matrix: bool) -> Result<PathBuf, Error> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => fs::canonicalize(path)
            .map(|path| canonical_identity(&path))
            .map_err(|e| io("cannot inspect artifact", path, e)),
        Ok(_) => Err("artifact is not a file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => output_identity(path, matrix),
        Err(error) => Err(io("cannot inspect artifact", path, error)),
    }
}

fn validate_artifact_outputs(
    plan: &Plan,
    paths: &mut std::collections::HashSet<PathBuf>,
    matrix: bool,
) -> Result<(), Error> {
    for artifact in &plan.artifacts {
        let existing = fs::metadata(&artifact.path);
        let identity = if artifact.rebuild {
            output_identity(&artifact.path, matrix)?
        } else {
            input_identity(&artifact.path, matrix)?
        };
        if !paths.insert(identity) {
            return Err("duplicate artifact output path".into());
        }
        if artifact.rebuild {
            validate_writable_file(&artifact.path)?;
        }
        match existing {
            Ok(metadata) if !metadata.is_file() => return Err("artifact is not a file".into()),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(io("cannot inspect artifact", &artifact.path, error));
            }
            _ => {}
        }
        if artifact.rebuild || !artifact.path.exists() {
            let builder = artifact
                .build
                .as_ref()
                .ok_or("missing artifact and builder")?;
            if builder.tool == "node" {
                node_target(builder, artifact.target.as_ref())?;
                builder.entry.as_ref().ok_or("builder requires entry")?;
            } else if builder.tool == "uv" {
                uv_inputs(builder, artifact.target.as_ref())?;
            } else if builder.tool == "ruby" && ruby::mode(builder)? == "wrapper" {
                ruby::validate(builder)?;
                builder.entry.as_ref().ok_or("builder requires entry")?;
            } else if builder.tool == "script" {
                if plan.source_script.is_none() {
                    return Err("script builder requires a vpack.ts or vpack.js config".into());
                }
            } else {
                builder_argv_for_target(builder, Path::new("output"), artifact.target.as_ref())?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn package_filename(plan: &Plan, package: &Package) -> Result<String, Error> {
    let filename = if let Some(tmpl) = &package.name_template {
        let ctx = pro::template_context(plan, package.target.as_ref(), &LoadOptions::default());
        let rendered = template::render(tmpl, &ctx)?;
        if package.format == "binary" || rendered.ends_with(&format!(".{}", package.format)) {
            rendered
        } else if matches!(
            package.format.as_str(),
            "tar" | "tar.gz" | "tar.xz" | "tar.zst" | "zip" | "deb" | "rpm"
        ) {
            format!("{rendered}.{}", package.format)
        } else {
            rendered
        }
    } else if package.format == "binary" {
        if let Some(target) = &package.target {
            let ext = if target.os == "windows" { ".exe" } else { "" };
            let arch = plan.display_arch(&target.arch);
            format!(
                "{}-{}-{}-{arch}{ext}",
                plan.project.name, plan.project.version, target.os
            )
        } else {
            format!("{}-{}", plan.project.name, plan.project.version)
        }
    } else if package.format == "pacman" {
        let pm = package.pacman.as_ref().ok_or("pacman requires metadata")?;
        if pm.backend.as_deref() == Some("pkgbuild") {
            format!("{}-PKGBUILD", plan.project.name)
        } else {
            format!(
                "{}-{}-1-{}.pkg.tar.gz",
                plan.project.name, plan.project.version, pm.architecture
            )
        }
    } else if package.format == "npm" && package.target.is_some() {
        let target = package.target.as_ref().ok_or("npm requires target")?;
        let arch = plan.display_arch(&target.arch);
        format!(
            "{}-{}-{}-{arch}.tgz",
            plan.project.name, plan.project.version, target.os
        )
    } else if package.format == "cargo-binstall" {
        let target = binstall::target(plan, package)?;
        format!(
            "{}-{}-v{}.tgz",
            plan.project.name,
            binstall::triple(target)?,
            plan.project.version
        )
    } else if matches!(package.format.as_str(), "choco" | "chocolatey") {
        let meta = package.choco.as_ref().ok_or("choco requires metadata")?;
        let id = meta.id.as_deref().unwrap_or(&plan.project.name);
        if meta.output_mode.as_deref() == Some("source") {
            format!("{id}-{}-choco", plan.project.version)
        } else {
            format!("{id}.{}.nupkg", plan.project.version)
        }
    } else if matches!(package.format.as_str(), "msi" | "wix") {
        let meta = package.msi.as_ref().ok_or("msi requires metadata")?;
        let arch = meta.architecture.as_deref().unwrap_or("x64");
        let ext = if meta.mode.as_deref() == Some("wix") {
            "msi"
        } else {
            "wxs"
        };
        format!(
            "{}-{}-{arch}.{ext}",
            plan.project.name, plan.project.version
        )
    } else if matches!(package.format.as_str(), "msix" | "appx") {
        let meta = package.msix.as_ref().ok_or("msix requires metadata")?;
        if meta.mode.as_deref() == Some("manifest") {
            "AppxManifest.xml".to_owned()
        } else {
            let arch = meta.architecture.as_deref().unwrap_or("x64");
            format!(
                "{}-{}-{arch}.{}",
                plan.project.name, plan.project.version, package.format
            )
        }
    } else if package.format == "flatpak" {
        let meta = package
            .flatpak
            .as_ref()
            .ok_or("flatpak requires metadata")?;
        format!("{}.yml", meta.app_id)
    } else if matches!(package.format.as_str(), "docker" | "oci") {
        let meta = package.docker.as_ref().ok_or("docker requires metadata")?;
        let target_suffix = package.target.as_ref().map_or_else(String::new, |target| {
            format!("-{}-{}", target.os, plan.display_arch(&target.arch))
        });
        if meta.mode.as_deref() == Some("dockerfile") {
            format!(
                "{}-{}{target_suffix}.Dockerfile",
                plan.project.name, plan.project.version
            )
        } else {
            format!(
                "{}-{}{target_suffix}.oci.tar",
                plan.project.name, plan.project.version
            )
        }
    } else if package.format == "ports" {
        format!("{}-{}-port.tar.gz", plan.project.name, plan.project.version)
    } else if package.format == "macos-pkg" {
        macos_pkg::output_filename(plan, package)?
    } else if let Some(target) = &package.target {
        let arch = plan.display_arch(&target.arch);
        format!(
            "{}-{}-{}-{arch}.{}",
            plan.project.name, plan.project.version, target.os, package.format
        )
    } else if package.format == "remote-sh" && release_installer::is_release(package) {
        format!("{}-{}-install.sh", plan.project.name, plan.project.version)
    } else if package.format == "remote-ps1" {
        format!("{}-{}-install.ps1", plan.project.name, plan.project.version)
    } else if package.format == "brew" {
        format!("{}.rb", plan.project.name)
    } else if package.format == "scoop" {
        format!("{}.json", plan.project.name)
    } else if package.format == "winget" {
        format!(
            "{}.yaml",
            package
                .winget
                .as_ref()
                .ok_or("winget requires metadata")?
                .identifier
        )
    } else if package.format == "npm" {
        format!("{}-{}.tgz", plan.project.name, plan.project.version)
    } else if package.format == "nuget" {
        format!(
            "{}.{}.nupkg",
            package
                .nuget
                .as_ref()
                .ok_or("nuget requires metadata")?
                .package_id,
            plan.project.version
        )
    } else if package.format == "deb" {
        format!(
            "{}-{}_{}.deb",
            plan.project.name,
            plan.project.version,
            package
                .deb
                .as_ref()
                .ok_or("deb requires metadata")?
                .architecture
        )
    } else if package.format == "rpm" {
        let rpm = package.rpm.as_ref().ok_or("rpm requires metadata")?;
        format!(
            "{}-{}-{}.{}.rpm",
            plan.project.name, plan.project.version, rpm.release, rpm.architecture
        )
    } else if package.format.starts_with("install.") {
        package.format.clone()
    } else {
        format!(
            "{}-{}.{}",
            plan.project.name, plan.project.version, package.format
        )
    };
    if filename.is_empty()
        || filename.contains(['/', '\\', ':'])
        || filename.ends_with(['.', ' '])
        || filename.chars().any(char::is_control)
    {
        return Err("invalid output filename".into());
    }
    Ok(filename)
}

fn checksum_filename(plan: &Plan, algorithm: &str) -> Result<String, Error> {
    let default = vaelpack_checksum::filename(algorithm)?;
    let name = if let Some(template) = &plan.checksum.name_template {
        let context = pro::template_context(plan, None, &LoadOptions::default());
        template::render(template, &context)?
    } else {
        default.to_owned()
    };
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
        return Err("invalid checksum filename".into());
    }
    Ok(name)
}

/// Returns the explicitly planned files belonging to a release under `dist`.
///
/// The result includes configured package outputs, artifacts whose configured paths are
/// inside `dist`, and requested checksums. It intentionally excludes unrelated files.
///
/// # Errors
/// Returns an error when a package output name or checksum algorithm is invalid.
pub fn release_output_paths(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    let mut outputs = Vec::new();
    for artifact in &plan.artifacts {
        if artifact.path.starts_with(&plan.dist) && !outputs.contains(&artifact.path) {
            outputs.push(artifact.path.clone());
        }
    }
    for package in &plan.packages {
        let path = plan.dist.join(package_filename(plan, package)?);
        outputs.push(path);
    }
    for algorithm in &plan.checksum.algorithms {
        let filename = checksum_filename(plan, algorithm)?;
        let path = plan.dist.join(filename);
        outputs.push(path);
    }
    if let Some(config) = &plan.sbom {
        for format in &config.formats {
            let suffix = match format.as_str() {
                "spdx" => "spdx.json",
                "cyclonedx" => "cdx.json",
                _ => return Err(format!("unsupported sbom format {format}").into()),
            };
            let path = plan.dist.join(format!(
                "{}-{}.{}",
                plan.project.name, plan.project.version, suffix
            ));
            outputs.push(path);
        }
    }
    if plan
        .changelog
        .as_ref()
        .is_some_and(|config| !config.disable)
    {
        outputs.push(plan.dist.join("CHANGELOG.md"));
    }
    Ok(outputs)
}

/// Validates planned release output paths without opening or reading output files.
///
/// # Errors
/// Returns an error if a path component is a symlink/reparse point or an
/// existing output is not a safe regular file.
pub fn validate_release_output_paths(plan: &Plan) -> Result<(), Error> {
    validate_release_output_paths_with_extra(plan, &[])
}

/// Validates release outputs plus caller-supplied additional destinations.
///
/// # Errors
/// Returns an error for unsafe paths or aliases among any planned destinations.
pub fn validate_release_output_paths_with_extra(
    plan: &Plan,
    extra: &[PathBuf],
) -> Result<(), Error> {
    let mut identities = std::collections::HashSet::new();
    let mut all_paths = complete_release_output_paths(plan)?;
    all_paths.extend(extra.iter().cloned());
    for path in all_paths {
        let identity = output_identity(&path, has_matrix(plan))
            .map_err(|_| Error::Invalid("unsafe release output path".into()))?;
        if !identities.insert(identity) {
            return Err("release output destinations collide".into());
        }
        validate_writable_file(&path)
            .map_err(|_| Error::Invalid("unsafe release output file".into()))?;
    }
    Ok(())
}

/// Validates a single additional output path without opening its contents.
///
/// # Errors
/// Returns an error if the path contains symlinks/reparse points or aliases an
/// existing unsafe output.
pub fn validate_output_path(path: &Path) -> Result<(), Error> {
    output_identity(path, false)
        .map_err(|_| Error::Invalid("unsafe release output path".into()))?;
    validate_writable_file(path).map_err(|_| Error::Invalid("unsafe release output file".into()))
}

#[allow(clippy::too_many_lines)]
fn complete_release_output_paths(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    let mut paths = release_output_paths(plan)?;
    let mut package_files = Vec::new();
    for package in &plan.packages {
        if package.format.starts_with("install.") {
            for id in &package.artifacts {
                let artifact = plan
                    .artifacts
                    .iter()
                    .find(|artifact| &artifact.id == id)
                    .ok_or("unknown package artifact")?;
                let dest = plan.dist.join(
                    artifact
                        .path
                        .file_name()
                        .ok_or("invalid artifact filename")?,
                );
                if !package_files.contains(&dest) {
                    if !plan.artifacts.iter().any(|item| item.path == dest) {
                        paths.push(dest.clone());
                    }
                    package_files.push(dest);
                }
            }
        }
    }
    package_files.extend(
        plan.packages
            .iter()
            .map(|package| package_filename(plan, package).map(|name| plan.dist.join(name)))
            .collect::<Result<Vec<_>, _>>()?,
    );
    if let Some(sbom) = &plan.sbom {
        for format in &sbom.formats {
            let suffix = match format.as_str() {
                "spdx" => "spdx.json",
                "cyclonedx" => "cdx.json",
                _ => return Err(format!("unsupported sbom format {format}").into()),
            };
            package_files.push(plan.dist.join(format!(
                "{}-{}.{}",
                plan.project.name, plan.project.version, suffix
            )));
        }
    }
    if plan
        .changelog
        .as_ref()
        .is_some_and(|config| !config.disable)
    {
        package_files.push(plan.dist.join("CHANGELOG.md"));
    }
    let mut split_checksum_targets = Vec::new();
    if plan.checksum.split {
        for source in &package_files {
            for algorithm in &plan.checksum.algorithms {
                let path = PathBuf::from(format!("{}.{algorithm}", source.display()));
                split_checksum_targets.push(path.clone());
                paths.push(path);
            }
        }
    }
    if let Some(sign) = &plan.sign {
        let ext = pro::checked_signature_extension(sign.signature_ext.as_deref().unwrap_or(
            match sign.mode.as_str() {
                "gpg" => ".asc",
                _ => ".sig",
            },
        ))?;
        let mut checksum_targets = Vec::new();
        for algorithm in &plan.checksum.algorithms {
            let name = checksum_filename(plan, algorithm)?;
            checksum_targets.push(plan.dist.join(name));
        }
        if plan.checksum.split {
            checksum_targets.extend(split_checksum_targets);
        }
        let targets: Vec<PathBuf> = match sign.artifacts.as_deref().unwrap_or("checksum") {
            "all" => package_files
                .iter()
                .chain(checksum_targets.iter())
                .cloned()
                .collect(),
            "package" => package_files.clone(),
            "checksum" => checksum_targets,
            _ => return Err("unsupported signing artifact selector".into()),
        };
        for target in targets {
            paths.push(PathBuf::from(format!("{}{ext}", target.display())));
        }
    }
    for artifact in plan
        .artifacts
        .iter()
        .filter(|artifact| artifact.path.starts_with(&plan.dist))
    {
        if !paths.contains(&artifact.path) {
            paths.push(artifact.path.clone());
        }
    }
    Ok(paths)
}

/// Returns the planned release assets, including configured auxiliary outputs.
///
/// Unlike [`package_with_outputs`], this does not require files to exist and
/// does not read their contents. It is intended for dry-run manifests.
///
/// # Errors
/// Returns an error for invalid package names, templates, checksums, or SBOM formats.
pub fn planned_release_assets(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    complete_release_output_paths(plan)
}

/// Predicts files produced by a release, accounting for reused inputs.
///
/// `changelog` is the destination of an explicitly requested changelog that
/// will be supplied to [`package_release_with_outputs`].
///
/// # Errors
/// Returns an error for invalid paths, names, or signing configuration.
#[allow(clippy::too_many_lines)]
pub fn planned_release_assets_for_run(
    plan: &Plan,
    build_missing: bool,
    changelog: Option<&Path>,
) -> Result<Vec<PathBuf>, Error> {
    let copied_installer_sources: std::collections::HashSet<PathBuf> = plan
        .packages
        .iter()
        .filter(|package| package.format.starts_with("install."))
        .flat_map(|package| package.artifacts.iter())
        .filter_map(|id| plan.artifacts.iter().find(|artifact| &artifact.id == id))
        .filter(|artifact| {
            artifact
                .path
                .file_name()
                .is_some_and(|name| artifact.path != plan.dist.join(name))
        })
        .map(|artifact| artifact.path.clone())
        .collect();
    let mut package_files = Vec::new();
    for package in &plan.packages {
        if package.format.starts_with("install.") {
            for id in &package.artifacts {
                let artifact = plan
                    .artifacts
                    .iter()
                    .find(|a| &a.id == id)
                    .ok_or("unknown package artifact")?;
                let dest = plan.dist.join(
                    artifact
                        .path
                        .file_name()
                        .ok_or("invalid artifact filename")?,
                );
                let reused =
                    !build_missing && dest == artifact.path && dest.is_file() && !artifact.rebuild;
                if !reused
                    && output_identity(&dest, has_matrix(plan))?
                        != input_identity(&artifact.path, has_matrix(plan))?
                    && !package_files.contains(&dest)
                {
                    package_files.push(dest);
                } else if build_missing
                    && (artifact.rebuild || !artifact.path.is_file())
                    && artifact.path
                        == plan.dist.join(
                            artifact
                                .path
                                .file_name()
                                .ok_or("invalid artifact filename")?,
                        )
                    && !package_files.contains(&artifact.path)
                {
                    package_files.push(artifact.path.clone());
                }
            }
        }
        package_files.push(plan.dist.join(package_filename(plan, package)?));
    }
    if let Some(sbom) = &plan.sbom {
        for format in &sbom.formats {
            let suffix = match format.as_str() {
                "spdx" => "spdx.json",
                "cyclonedx" => "cdx.json",
                _ => return Err("unsupported sbom format".into()),
            };
            package_files.push(plan.dist.join(format!(
                "{}-{}.{}",
                plan.project.name, plan.project.version, suffix
            )));
        }
    }
    if let Some(path) = changelog {
        package_files.push(path.to_owned());
    } else if plan.changelog.as_ref().is_some_and(|cfg| !cfg.disable)
        && changelog::read_git_commits(Path::new("."), None, None).is_ok()
    {
        package_files.push(plan.dist.join("CHANGELOG.md"));
    }
    if !plan.checksum.algorithms.is_empty() {
        let mut names = std::collections::HashSet::new();
        for path in &package_files {
            if !names.insert(path.file_name().ok_or("invalid output filename")?) {
                return Err("checksum inputs have duplicate filenames".into());
            }
        }
    }
    let mut checksums = Vec::new();
    for algorithm in &plan.checksum.algorithms {
        if plan.checksum.split {
            checksums.extend(
                package_files
                    .iter()
                    .map(|p| PathBuf::from(format!("{}.{algorithm}", p.display()))),
            );
        }
        checksums.push(plan.dist.join(checksum_filename(plan, algorithm)?));
    }
    let mut result = package_files.clone();
    if let Some(sign) = &plan.sign {
        let extension = pro::checked_signature_extension(
            sign.signature_ext
                .as_deref()
                .unwrap_or(if sign.mode == "gpg" { ".asc" } else { ".sig" }),
        )?;
        let targets: Vec<&PathBuf> = match sign.artifacts.as_deref().unwrap_or("checksum") {
            "all" => package_files.iter().chain(&checksums).collect(),
            "package" => package_files.iter().collect(),
            "checksum" => checksums.iter().collect(),
            _ => return Err("unsupported signing artifact selector".into()),
        };
        result.extend(
            targets
                .into_iter()
                .map(|p| PathBuf::from(format!("{}{extension}", p.display()))),
        );
    }
    result.extend(checksums);
    if build_missing {
        for artifact in &plan.artifacts {
            if artifact.path.starts_with(&plan.dist)
                && (artifact.rebuild || !artifact.path.is_file())
                && !result.contains(&artifact.path)
                && !copied_installer_sources.contains(&artifact.path)
            {
                result.push(artifact.path.clone());
            }
        }
        for binary in &plan.universal_binaries {
            if binary.output.starts_with(&plan.dist) && !result.contains(&binary.output) {
                result.push(binary.output.clone());
            }
        }
    }
    Ok(result)
}

/// Preflights an explicit changelog and its checksum and signature destinations.
///
/// # Errors
/// Returns an error if any destination is unsafe or collides with another output or input.
pub fn validate_release_changelog(plan: &Plan, path: &Path) -> Result<(), Error> {
    let mut base = plan.clone();
    base.changelog = None;
    planned_release_assets_for_run(&base, false, Some(path))?;
    let mut extra = vec![path.to_owned()];
    let mut split = Vec::new();
    if plan.checksum.split {
        for algorithm in &plan.checksum.algorithms {
            split.push(PathBuf::from(format!("{}.{algorithm}", path.display())));
        }
        extra.extend(split.iter().cloned());
    }
    if let Some(sign) = &plan.sign {
        let ext = pro::checked_signature_extension(
            sign.signature_ext
                .as_deref()
                .unwrap_or(if sign.mode == "gpg" { ".asc" } else { ".sig" }),
        )?;
        match sign.artifacts.as_deref().unwrap_or("checksum") {
            "all" => {
                extra.push(PathBuf::from(format!("{}{ext}", path.display())));
                extra.extend(
                    split
                        .iter()
                        .map(|p| PathBuf::from(format!("{}{ext}", p.display()))),
                );
            }
            "package" => extra.push(PathBuf::from(format!("{}{ext}", path.display()))),
            "checksum" => extra.extend(
                split
                    .iter()
                    .map(|p| PathBuf::from(format!("{}{ext}", p.display()))),
            ),
            _ => return Err("unsupported signing artifact selector".into()),
        }
    }
    validate_release_output_paths_with_extra(&base, &extra)?;
    for destination in &extra {
        let identity = output_identity(destination, has_matrix(plan))?;
        for artifact in &plan.artifacts {
            if identity == input_identity(&artifact.path, has_matrix(plan))? {
                return Err("changelog destination aliases an artifact".into());
            }
            if destination.exists()
                && artifact.path.exists()
                && same_file::is_same_file(destination, &artifact.path)
                    .map_err(|_| "cannot compare changelog destination")?
            {
                return Err("changelog destination aliases an artifact".into());
            }
        }
    }
    Ok(())
}

fn validate_package_target(plan: &Plan, package: &Package) -> Result<(), Error> {
    if let Some(target) = &package.target
        && (!plan.targets.contains(target)
            || !matches!(
                package.format.as_str(),
                "zip"
                    | "tar"
                    | "tar.gz"
                    | "tar.xz"
                    | "tar.zst"
                    | "binary"
                    | "deb"
                    | "rpm"
                    | "pacman"
                    | "flatpak"
                    | "docker"
                    | "oci"
                    | "ports"
                    | "macos-pkg"
                    | "msi"
                    | "wix"
                    | "msix"
                    | "appx"
                    | "choco"
                    | "chocolatey"
                    | "npm"
                    | "cargo-binstall"
                    | "install.sh"
                    | "install.ps1"
                    | "custom"
            ))
    {
        return Err("invalid matrix package target or format".into());
    }
    if let Some(target) = &package.target {
        match package.format.as_str() {
            "install.sh" if !matches!(target.os.as_str(), "linux" | "macos") => {
                return Err("bash installer requires a Linux or macOS target".into());
            }
            "install.ps1" if target.os != "windows" => {
                return Err("PowerShell installer requires a Windows target".into());
            }
            _ => {}
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn validate_output_paths(plan: &Plan, package_preflight: bool) -> Result<(), Error> {
    let mut paths = std::collections::HashSet::new();
    let matrix = has_matrix(plan);
    validate_artifact_outputs(plan, &mut paths, matrix)?;
    let mut outputs = std::collections::HashSet::new();
    let mut installer_copies = HashMap::new();
    for package in &plan.packages {
        if !package_preflight && package.format == "nuget" {
            continue;
        }
        if !FORMATS
            .iter()
            .any(|(name, supported)| *name == package.format && *supported)
        {
            return Err(Error::UnsupportedFormat(package.format.clone()));
        }
        if package.format.starts_with("install.") && package.artifacts.len() != 1 {
            return Err("installer requires exactly one artifact".into());
        }
        if package.format == "macos-pkg" {
            macos_pkg::validate(package)?;
        }
        let key = package_filename(plan, package)?;
        if !outputs.insert(key) {
            return Err("duplicate package output".into());
        }
        validate_package_target(plan, package)?;
        let filename = package_filename(plan, package)?;
        let output = plan.dist.join(filename);
        if !paths.insert(output_identity(&output, matrix)?) {
            return Err(
                "duplicate artifact or package output path: output destination aliases artifact"
                    .into(),
            );
        }
        validate_writable_file(&output)?;
        let mut names = std::collections::HashSet::new();
        for id in &package.artifacts {
            let artifact = plan
                .artifacts
                .iter()
                .find(|a| &a.id == id)
                .ok_or("unknown package artifact")?;
            if artifact.target.is_some() && artifact.target != package.target {
                return Err("package and artifact targets differ".into());
            }
            if artifact
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .is_none()
            {
                return Err("invalid artifact filename".into());
            }
            if !names.insert(
                artifact
                    .path
                    .file_name()
                    .ok_or("invalid artifact filename")?,
            ) {
                return Err("duplicate package artifact filename".into());
            }
            if package.format.starts_with("install.") {
                let name = artifact
                    .path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .ok_or("invalid artifact filename")?;
                if !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                {
                    return Err("unsafe artifact filename".into());
                }
                let dest = plan.dist.join(
                    artifact
                        .path
                        .file_name()
                        .ok_or("invalid artifact filename")?,
                );
                let identity = output_identity(&dest, matrix)?;
                let source = input_identity(&artifact.path, matrix)?;
                if identity != source {
                    if let Some(previous) = installer_copies.get(&identity) {
                        if previous != &source {
                            return Err("duplicate installer output path: output destination aliases artifact".into());
                        }
                    } else {
                        if !paths.insert(identity.clone()) {
                            return Err("duplicate installer output path: output destination aliases artifact".into());
                        }
                        installer_copies.insert(identity, source);
                        validate_writable_file(&dest)?;
                    }
                }
            }
        }
    }
    validate_checksum_outputs(plan, &mut paths, matrix)
}

fn validate_checksum_outputs(
    plan: &Plan,
    paths: &mut std::collections::HashSet<PathBuf>,
    matrix: bool,
) -> Result<(), Error> {
    for algorithm in &plan.checksum.algorithms {
        let path = plan.dist.join(checksum_filename(plan, algorithm)?);
        if !paths.insert(output_identity(&path, matrix)?) {
            return Err(
                "duplicate checksum output path: output destination aliases artifact".into(),
            );
        }
        validate_writable_file(&path)?;
    }
    Ok(())
}

// Resolve existing ancestors too, so a not-yet-built artifact cannot hide behind
// a symlinked directory. Filesystem changes during preflight/execution are unsupported.
fn resolved_path(path: &Path) -> Result<PathBuf, Error> {
    match fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match fs::symlink_metadata(path) {
                Ok(_) => return Err("cannot resolve path".into()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io("cannot inspect path", path, error)),
            }
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let name = path.file_name().ok_or("cannot resolve path")?;
            Ok(resolved_path(parent)?.join(name))
        }
        Err(error) => Err(io("cannot resolve path", path, error)),
    }
}

fn preflight(plan: &Plan) -> Result<(), Error> {
    // Preflight every destination before building or writing any output.
    let artifacts: HashMap<_, _> = plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut destinations = std::collections::HashSet::new();
    let mut installer_copies = HashMap::new();
    for package in &plan.packages {
        if !FORMATS
            .iter()
            .any(|(name, supported)| *name == package.format && *supported)
        {
            return Err(Error::UnsupportedFormat(package.format.clone()));
        }
        let paths: Vec<PathBuf> = package
            .artifacts
            .iter()
            .map(|id| {
                artifacts
                    .get(id.as_str())
                    .map(|a| a.path.clone())
                    .ok_or_else(|| Error::Invalid(format!("unknown artifact {id}")))
            })
            .collect::<Result<_, _>>()?;
        let name = package_filename(plan, package)?;
        if !destinations.insert(name) {
            return Err("duplicate output destination".into());
        }
        if package.format.starts_with("install.") {
            for path in &paths {
                let name = path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .ok_or("invalid artifact filename")?
                    .to_owned();
                if let Some(previous) = installer_copies.get(&name) {
                    if previous != path {
                        return Err("duplicate output destination".into());
                    }
                } else {
                    if !destinations.insert(name.clone()) {
                        return Err("duplicate output destination".into());
                    }
                    installer_copies.insert(name, path.clone());
                }
            }
        }
    }
    for algorithm in &plan.checksum.algorithms {
        if !destinations.insert(checksum_filename(plan, algorithm)?) {
            return Err("duplicate output destination".into());
        }
    }
    check_destination_artifact_aliases(plan, destinations, &installer_copies)
}

fn check_destination_artifact_aliases(
    plan: &Plan,
    destinations: std::collections::HashSet<String>,
    installer_copies: &HashMap<String, PathBuf>,
) -> Result<(), Error> {
    let artifact_paths = plan
        .artifacts
        .iter()
        .map(|artifact| {
            let resolved = resolved_path(&artifact.path)?;
            let exists = match fs::metadata(&artifact.path) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(io("cannot inspect artifact", &artifact.path, error)),
            };
            Ok((&artifact.path, resolved, exists))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut existing = Vec::new();
    for name in destinations {
        let path = plan.dist.join(&name);
        let resolved = resolved_path(&path)?;
        let output_exists = match fs::metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(io("cannot inspect output destination", &path, error)),
        };
        for (artifact, artifact_resolved, artifact_exists) in &artifact_paths {
            // The installer reuses this existing file without copying or modifying it.
            if output_exists && path == **artifact && installer_copies.get(&name) == Some(*artifact)
            {
                continue;
            }
            if resolved == *artifact_resolved
                || (output_exists
                    && *artifact_exists
                    && same_file::is_same_file(&path, artifact)
                        .map_err(|e| io("cannot compare artifact and destination", &path, e))?)
            {
                return Err("output destination aliases artifact".into());
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("output destination is a symlink".into());
            }
            Ok(_) => {
                for previous in &existing {
                    if same_file::is_same_file(&path, previous)
                        .map_err(|e| io("cannot compare destinations", &path, e))?
                    {
                        return Err("duplicate output destination".into());
                    }
                }
                existing.push(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io("cannot inspect output destination", &path, error)),
        }
    }
    Ok(())
}
fn preflight_package(plan: &Plan) -> Result<(), Error> {
    validate_outputs(plan, true)?;
    preflight(plan)?;
    if plan.packages.iter().any(|p| {
        p.format == "pacman"
            && p.pacman
                .as_ref()
                .and_then(|m| m.backend.as_deref())
                .unwrap_or("makepkg")
                == "makepkg"
    }) {
        pacman::check_makepkg()?;
    }
    Ok(())
}

fn copy_installer_artifacts(
    plan: &Plan,
    paths: &[PathBuf],
    outputs: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    for path in paths {
        let dest = plan
            .dist
            .join(path.file_name().ok_or("invalid artifact filename")?);
        if output_identity(&dest, has_matrix(plan))? != input_identity(path, has_matrix(plan))?
            && !outputs.contains(&dest)
        {
            fs::copy(path, &dest).map_err(|e| io("cannot copy installer artifact", path, e))?;
            outputs.push(dest);
        }
    }
    Ok(())
}

/// Builds artifacts, creates requested packages and checksum files.
///
/// Filesystem paths must not be modified concurrently with this operation.
/// Pacman packaging invokes makepkg as the current unprivileged user. Its BUILDINFO
/// describes the packaging environment, not the executable's build, and embeds local
/// paths and installed-package information. Inherited environment variables other than
/// PATH are not passed to makepkg; system makepkg configuration remains in effect.
/// Set `VPACK_MAKEPKG_DIAGNOSTICS=1` to capture up to 64 KiB of makepkg output on
/// failure in the structured error. It can contain sensitive paths or private data.
/// The error display excludes this output; callers choose whether to display it.
/// Scoop writes only a local manifest for an author-supplied public ZIP URL and
/// digest; it does not fetch, verify, upload, or publish the release asset.
/// `WinGet` writes a local singleton manifest from author-supplied metadata and
/// does not fetch, verify, execute, upload, or publish the installer.
/// Homebrew writes only a local formula; see [`BrewMetadata`] for its
/// single-package, no-artifact, no-matrix restrictions and side effects.
/// npm matrix packages are local tarballs, not a registry platform-selection or
/// publishing solution; see [`NpmMetadata`].
/// `nuget` builds a single .NET tool package from a declared project with
/// `dotnet pack --no-restore`; see [`NugetMetadata`]. Its project, cache, and
/// planned-write checks run only for packaging, so a standalone build does not
/// evaluate the `NuGet` project.
/// A matrix installer package must reference exactly one matrix artifact. Its
/// **filename**, not just its parent directory, must contain both `{os}` and
/// `{arch}`; both are expanded for every configured target. Every target must
/// be compatible with the selected format: `install.sh` accepts Linux and macOS,
/// while `install.ps1` accepts Windows. The generated script is named
/// `{project}-{version}-{os}-{arch}.install.sh` or `.install.ps1`, and its
/// target-specific payload is copied alongside it under its expanded filename.
/// Scripts install that filename under the supplied prefix's `bin` directory.
/// Scripts may be cross-generated; generation does not execute or validate them
/// on the target platform or download or publish their payloads.
/// No reproducibility is promised.
///
/// # Example
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use std::{fs, path::Path};
///
/// // Run from a directory containing these two prebuilt local artifacts.
/// fs::write("app-linux-x86_64", b"x86_64 executable")?;
/// fs::write("app-linux-aarch64", b"aarch64 executable")?;
/// fs::write("vpack.toml", r#"
/// schema = 1
/// dist = "dist"
/// [project]
/// name = "app"
/// version = "1.0.0"
/// [[target]]
/// os = "linux"
/// arch = "x86_64"
/// [[target]]
/// os = "linux"
/// arch = "aarch64"
/// [[artifact]]
/// id = "app"
/// path = "app-{os}-{arch}"
/// matrix = true
/// [[package]]
/// format = "install.sh"
/// artifacts = ["app"]
/// "#)?;
/// let plan = vaelpack_plan::load(Path::new("vpack.toml"))?;
/// vaelpack_plan::package(&plan)?;
/// assert!(Path::new("dist/app-1.0.0-linux-x86_64.install.sh").is_file());
/// assert!(Path::new("dist/app-linux-aarch64").is_file());
/// # Ok(())
/// # }
/// ```
///
/// Every existing component of each output path must be a regular directory
/// or file; symlinks and Windows reparse points are rejected before
/// canonicalization or any builder runs.
///
/// # Errors
/// Returns an error for invalid or unsupported plans or failed operations.
/// Preflight rejects invalid outputs before building; later failures may leave
/// artifacts, a distribution directory, or earlier outputs in place.
#[allow(clippy::too_many_lines)]
pub fn package(plan: &Plan) -> Result<(), Error> {
    package_with_outputs(plan).map(|_| ())
}

/// Packages a release and returns the files written by this invocation.
///
/// The returned paths include package files, generated SBOMs, changelog,
/// installer copies, and checksum files. Failed packaging may leave earlier
/// outputs in place; no output list is returned on failure.
///
/// # Errors
/// Returns an error for invalid plans, unsafe output paths, or failed build,
/// package, checksum, SBOM, changelog, or signing operations.
#[allow(clippy::too_many_lines)]
pub fn package_with_outputs(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    package_with_outputs_inner(plan, true, None)
}

/// Packages using only existing artifacts and returns outputs written.
///
/// This is intended for release orchestration with an explicit build skip.
///
/// # Errors
/// Returns an error if an artifact is missing or packaging fails.
pub fn package_prebuilt_with_outputs(plan: &Plan) -> Result<Vec<PathBuf>, Error> {
    package_with_outputs_inner(plan, false, None)
}

/// Packages a release with an already rendered changelog, before checksumming and signing.
///
/// # Errors
/// Returns an error for unsafe output paths or failed packaging operations.
pub fn package_release_with_outputs(
    plan: &Plan,
    build_missing: bool,
    changelog: Option<(&Path, &str)>,
) -> Result<Vec<PathBuf>, Error> {
    if changelog.is_some() {
        let mut base = plan.clone();
        base.changelog = None;
        package_with_outputs_inner(&base, build_missing, changelog)
    } else {
        package_with_outputs_inner(plan, build_missing, None)
    }
}

#[allow(clippy::too_many_lines)]
fn package_with_outputs_inner(
    plan: &Plan,
    build_missing: bool,
    extra_changelog: Option<(&Path, &str)>,
) -> Result<Vec<PathBuf>, Error> {
    if let Some((path, _)) = extra_changelog {
        validate_release_changelog(plan, path)?;
    }
    preflight_package(plan)?;
    let artifacts: HashMap<_, _> = plan.artifacts.iter().map(|a| (a.id.as_str(), a)).collect();
    let built_outputs = if build_missing {
        build_with_outputs(plan)?
    } else {
        Vec::new()
    };
    let installer_payloads: Vec<PathBuf> = if build_missing {
        plan.packages
            .iter()
            .filter(|package| package.format.starts_with("install."))
            .flat_map(|package| package.artifacts.iter())
            .filter_map(|id| artifacts.get(id.as_str()))
            .filter(|artifact| {
                built_outputs.contains(&artifact.path)
                    && artifact.path
                        == plan.dist.join(
                            artifact
                                .path
                                .file_name()
                                .expect("validated artifact filename"),
                        )
            })
            .map(|artifact| artifact.path.clone())
            .collect()
    } else {
        Vec::new()
    };
    run_js_lifecycle_hook(plan, "before_package")?;
    fs::create_dir_all(&plan.dist)
        .map_err(|e| io("cannot create dist directory", &plan.dist, e))?;
    let mut outputs = Vec::new();
    for package in &plan.packages {
        let paths: Vec<PathBuf> = package
            .artifacts
            .iter()
            .map(|id| {
                artifacts
                    .get(id.as_str())
                    .map(|p| p.path.clone())
                    .ok_or_else(|| Error::Invalid(format!("unknown artifact {id}")))
            })
            .collect::<Result<_, _>>()?;
        if package.format.starts_with("install.") {
            copy_installer_artifacts(plan, &paths, &mut outputs)?;
        }
        let dest = plan.dist.join(package_filename(plan, package)?);
        if package.format == "custom" {
            let hook_id = package
                .script_hook
                .as_deref()
                .ok_or("custom package format requires a run(ctx) function in vpack.ts/vpack.js")?;
            let (stage, staged) = staged_output(&dest)?;
            js_config::run_custom_packager(plan, package, hook_id, &staged, &paths)?;
            install_staged_output(&staged, &dest)?;
            drop(stage);
        } else if package.format == "nuget" {
            nuget::write(&dest, plan, package)?;
        } else if matches!(package.format.as_str(), "remote-sh" | "remote-ps1") {
            remote_installer::write(&dest, plan, package)?;
        } else if matches!(package.format.as_str(), "choco" | "chocolatey") {
            choco::write(
                &dest,
                plan,
                package.choco.as_ref().ok_or("choco requires metadata")?,
                &paths,
            )?;
        } else if matches!(package.format.as_str(), "msi" | "wix") {
            msi::write(
                &dest,
                plan,
                package.msi.as_ref().ok_or("msi requires metadata")?,
                &paths,
            )?;
        } else if matches!(package.format.as_str(), "msix" | "appx") {
            msix::write(
                &dest,
                plan,
                package.msix.as_ref().ok_or("msix requires metadata")?,
                &paths,
            )?;
        } else if package.format == "flatpak" {
            flatpak::write(
                &dest,
                plan,
                package
                    .flatpak
                    .as_ref()
                    .ok_or("flatpak requires metadata")?,
                &paths,
            )?;
        } else if matches!(package.format.as_str(), "docker" | "oci") {
            docker::write(
                &dest,
                plan,
                package.docker.as_ref().ok_or("docker requires metadata")?,
                &paths,
                package.target.as_ref(),
            )?;
        } else if package.format == "ports" {
            ports::write(
                &dest,
                plan,
                package.ports.as_ref().ok_or("ports requires metadata")?,
            )?;
        } else if package.format == "macos-pkg" {
            macos_pkg::write(&dest, plan, package, &paths)?;
        } else if package.format == "brew" {
            brew::write(&dest, plan, package)?;
        } else if package.format == "winget" {
            winget::write(&dest, &plan.project.version, package)?;
        } else if package.format == "scoop" {
            scoop::write(
                &dest,
                &plan.project.version,
                package.scoop.as_ref().ok_or("scoop requires metadata")?,
            )?;
        } else if package.format == "npm" {
            npm::write(
                &dest,
                &plan.project.name,
                &plan.project.version,
                package.npm.as_ref().ok_or("npm requires metadata")?,
                &paths[0],
            )?;
        } else if package.format == "cargo-binstall" {
            binstall::write(&dest, plan, package, &paths[0])?;
        } else if package.format == "pacman" {
            pacman::write(
                &dest,
                &plan.project.name,
                &plan.project.version,
                package.pacman.as_ref().ok_or("pacman requires metadata")?,
                &paths,
            )?;
        } else if package.format == "deb" {
            let deb = package.deb.as_ref().ok_or("deb requires metadata")?;
            vaelpack_archive::deb::write(
                &dest,
                &vaelpack_archive::deb::Metadata {
                    name: &plan.project.name,
                    version: &plan.project.version,
                    architecture: &deb.architecture,
                    maintainer: &deb.maintainer,
                    description: &deb.description,
                },
                &paths,
            )?;
        } else if package.format == "rpm" {
            let rpm = package.rpm.as_ref().ok_or("rpm requires metadata")?;
            vaelpack_archive::rpm::write(
                &dest,
                &vaelpack_archive::rpm::Metadata {
                    name: &plan.project.name,
                    version: &plan.project.version,
                    architecture: &rpm.architecture,
                    release: &rpm.release,
                    license: &rpm.license,
                    summary: &rpm.summary,
                    requires: &rpm.requires,
                },
                &paths,
            )?;
        } else {
            if package.deb.is_some() {
                return Err("deb metadata requires deb format".into());
            }
            let opts = build_archive_options(plan, package)?;
            vaelpack_archive::write_with_options(&package.format, &dest, &paths, &opts)?;
        }
        outputs.push(dest);
    }
    for path in installer_payloads {
        if !outputs.contains(&path) {
            outputs.push(path);
        }
    }
    if let Some(sbom_cfg) = &plan.sbom {
        let sbom_files = sbom::emit_for_release(
            &plan.project.name,
            &plan.project.version,
            &plan.dist,
            &outputs,
            sbom_cfg,
        )?;
        outputs.extend(sbom_files);
    }
    if let Some((path, content)) = extra_changelog {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|_| "cannot create changelog directory")?;
        }
        let (stage, staged) = staged_output(path)?;
        fs::write(&staged, content).map_err(|_| "cannot write changelog")?;
        install_staged_output(&staged, path)?;
        drop(stage);
        outputs.push(path.to_owned());
    } else if let Some(cl_cfg) = &plan.changelog
        && !cl_cfg.disable
    {
        let commits = changelog::read_git_commits(Path::new("."), None, None)?;
        let md = changelog::format_changelog(&commits, cl_cfg)?;
        let cl_path = plan.dist.join("CHANGELOG.md");
        fs::write(&cl_path, md).map_err(|e| io("cannot write changelog", &cl_path, e))?;
        outputs.push(cl_path);
    }
    let checksum_files = write_checksums(plan, &outputs)?;
    if let Some(sign_cfg) = &plan.sign {
        let signatures = pro::run_sign_hooks(sign_cfg, &outputs, &checksum_files)?;
        outputs.extend(signatures);
    }
    outputs.extend(checksum_files);
    for path in built_outputs
        .into_iter()
        .filter(|path| path.starts_with(&plan.dist))
    {
        let copied_installer_source = plan.packages.iter().any(|package| {
            package.format.starts_with("install.")
                && package.artifacts.iter().any(|id| {
                    artifacts.get(id.as_str()).is_some_and(|artifact| {
                        artifact.path == path
                            && plan.dist.join(
                                artifact
                                    .path
                                    .file_name()
                                    .expect("validated artifact filename"),
                            ) != path
                            && outputs.contains(
                                &plan.dist.join(
                                    artifact
                                        .path
                                        .file_name()
                                        .expect("validated artifact filename"),
                                ),
                            )
                    })
                })
        });
        if copied_installer_source {
            continue;
        }
        if !outputs.contains(&path) {
            outputs.push(path);
        }
    }
    if let Some(hooks) = &plan.hooks {
        pro::run_command_hooks(&hooks.after, plan)?;
    }
    run_js_lifecycle_hook(plan, "after_package")?;
    for path in &outputs {
        validate_output_path(path)?;
    }
    Ok(outputs)
}

// Give external producers an initially absent name in a private directory on
// the destination filesystem. A failure leaves the previous output untouched.
fn staged_output(dest: &Path) -> Result<(tempfile::TempDir, PathBuf), Error> {
    validate_output_path(dest)?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage =
        tempfile::tempdir_in(parent).map_err(|_| "cannot create output staging directory")?;
    let path = stage
        .path()
        .join(dest.file_name().ok_or("invalid output filename")?);
    Ok((stage, path))
}

fn install_staged_output(staged: &Path, dest: &Path) -> Result<(), Error> {
    validate_output_path(staged)?;
    if !fs::symlink_metadata(staged).is_ok_and(|metadata| metadata.file_type().is_file()) {
        return Err("producer did not create a regular output file".into());
    }
    validate_output_path(dest)?;
    fs::rename(staged, dest).map_err(|_| Error::Invalid("cannot install staged output".into()))
}

fn build_archive_options(
    plan: &Plan,
    package: &Package,
) -> Result<vaelpack_archive::ArchiveOptions, Error> {
    let wrap_in_directory = match &package.wrap_in_directory {
        None | Some(pro::WrapInDirectory::Bool(false)) => None,
        Some(pro::WrapInDirectory::Bool(true)) => {
            if let Some(target) = &package.target {
                let arch = plan.display_arch(&target.arch);
                Some(format!(
                    "{}-{}-{}-{arch}",
                    plan.project.name, plan.project.version, target.os
                ))
            } else {
                Some(format!("{}-{}", plan.project.name, plan.project.version))
            }
        }
        Some(pro::WrapInDirectory::Dir(tmpl)) => {
            let ctx = pro::template_context(plan, package.target.as_ref(), &LoadOptions::default());
            Some(template::render(tmpl, &ctx)?)
        }
    };
    let mut extra_files = Vec::with_capacity(package.files.len());
    for file in &package.files {
        let dst = match &file.dst {
            Some(d) => d.clone(),
            None => file
                .src
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("invalid extra file name")?
                .to_owned(),
        };
        extra_files.push((file.src.clone(), dst));
    }
    Ok(vaelpack_archive::ArchiveOptions {
        wrap_in_directory,
        extra_files,
        installer_project: Some(plan.project.name.clone()),
    })
}

fn write_checksums(plan: &Plan, outputs: &[PathBuf]) -> Result<Vec<PathBuf>, Error> {
    let mut written = Vec::new();
    for algorithm in &plan.checksum.algorithms {
        let mut contents = String::new();
        for path in outputs {
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or("invalid output filename")?;
            let digest = vaelpack_checksum::hash(algorithm, path)?;
            if plan.checksum.split {
                let split_path = PathBuf::from(format!("{}.{algorithm}", path.display()));
                fs::write(&split_path, format!("{digest}  {name}\n"))
                    .map_err(|e| io("cannot write split checksum", &split_path, e))?;
                written.push(split_path);
            }
            writeln!(contents, "{digest}  {name}").map_err(Error::Formatting)?;
        }
        let checksum_name = checksum_filename(plan, algorithm)?;
        let checksum_path = plan.dist.join(checksum_name);
        fs::write(&checksum_path, contents)
            .map_err(|e| io("cannot write checksums", &checksum_path, e))?;
        written.push(checksum_path);
    }
    Ok(written)
}
/// Copies generated distribution files to a local directory.
///
/// # Errors
/// Returns an error when the source or destination cannot be accessed.
pub fn publish_dir(plan: &Plan, output: &Path) -> Result<(), Error> {
    let planned = planned_release_assets_for_run(plan, true, None)?;
    validate_publish_files(&planned, output)?;
    let generated = package_with_outputs(plan)?;
    publish_files(&generated, output)
}

/// Copies only the supplied release output files to a local directory.
///
/// # Errors
/// Returns an error if the destination or any selected source cannot be accessed.
pub fn publish_files(files: &[PathBuf], output: &Path) -> Result<(), Error> {
    validate_publish_files(files, output)?;
    fs::create_dir_all(output).map_err(|e| io("cannot create publish directory", output, e))?;
    for source in files {
        let name = source
            .file_name()
            .ok_or("invalid release output filename")?;
        fs::copy(source, output.join(name)).map_err(|e| io("cannot publish file", source, e))?;
    }
    Ok(())
}

/// Validates a local publishing destination and all flattened file names.
///
/// # Errors
/// Returns an error for symlinked/reparse paths, unsafe existing destinations,
/// or duplicate basenames.
pub fn validate_publish_files(files: &[PathBuf], output: &Path) -> Result<(), Error> {
    output_identity(output, false)
        .map_err(|_| Error::Invalid("unsafe publish directory".into()))?;
    match fs::symlink_metadata(output) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err("publish destination is not a directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("cannot inspect publish destination".into()),
    }
    let mut names = std::collections::HashSet::new();
    let mut source_identities = std::collections::HashSet::new();
    for source in files {
        source_identities.insert(
            output_identity(source, false)
                .map_err(|_| Error::Invalid("unsafe publish source".into()))?,
        );
        validate_writable_file(source)
            .map_err(|_| Error::Invalid("unsafe publish source".into()))?;
    }
    for source in files {
        let name = source
            .file_name()
            .ok_or("invalid release output filename")?;
        if !names.insert(name.to_os_string()) {
            return Err("release outputs have duplicate publish filenames".into());
        }
        let dest = output.join(name);
        let identity = output_identity(&dest, false)
            .map_err(|_| Error::Invalid("unsafe publish destination".into()))?;
        if source_identities.contains(&identity) {
            return Err("publish destination aliases release source".into());
        }
        validate_writable_file(&dest)
            .map_err(|_| Error::Invalid("unsafe publish destination".into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn unicode_paths_strasse_and_eszet_are_not_conflated() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("straße");
        let b = temp.path().join("strasse");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        assert_ne!(
            super::canonical_identity(&std::fs::canonicalize(&a).unwrap()),
            super::canonical_identity(&std::fs::canonicalize(&b).unwrap())
        );
        assert_ne!(
            super::input_identity(&a, false).unwrap(),
            super::input_identity(&b, false).unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn uv_containment_rejects_differently_cased_windows_output() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("UvProj");
        std::fs::create_dir(&project).unwrap();
        let entry = project.join("main.py");
        let executable = temp.path().join("uv.exe");
        let python = temp.path().join("python.exe");
        std::fs::write(&entry, b"").unwrap();
        std::fs::write(&executable, b"").unwrap();
        std::fs::write(&python, b"").unwrap();
        let differently_cased_temp = std::ffi::OsString::from_wide(
            &std::env::temp_dir()
                .as_os_str()
                .encode_wide()
                .map(|unit| {
                    if let Ok(byte) = u8::try_from(unit) {
                        if byte.is_ascii_lowercase() {
                            u16::from(byte.to_ascii_uppercase())
                        } else if byte.is_ascii_uppercase() {
                            u16::from(byte.to_ascii_lowercase())
                        } else {
                            unit
                        }
                    } else {
                        unit
                    }
                })
                .collect::<Vec<_>>(),
        );
        let mut plan: super::Plan = serde_json::from_value(serde_json::json!({
           "schema": 1,
           "project": {"name": "test", "version": "1.0.0"},
           "dist": temp.path().join("dist"),
           "artifact": [{
               "id": "app",
               "path": temp.path().join("uvproj/out.bin"),
               "build": {
                   "tool": "uv",
                   "entry": entry,
                    "uv": {"project": "", "executable": executable, "python": python}
                }
            }]
        }))
        .unwrap();
        plan.artifacts[0]
            .build
            .as_mut()
            .unwrap()
            .uv
            .as_mut()
            .unwrap()
            .project = std::path::PathBuf::from(differently_cased_temp);
        let error = super::validated_build_temp_root(&plan).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("temporary directory is inside an active uv project"),
            "{error}"
        );
        let project_id = super::canonical_identity(&std::fs::canonicalize(&project).unwrap());
        super::ensure_uv_entry_inside_project(&project, &temp.path().join("uvproj/main.py"))
            .unwrap();
        let outside_entry = temp.path().join("outside.py");
        std::fs::write(&outside_entry, b"").unwrap();
        let error = super::ensure_uv_entry_inside_project(&project, &outside_entry).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("uv entry must be a file inside the project"),
            "{error}"
        );
        let inside_output = temp.path().join("uvproj/out.bin");
        let error = super::ensure_output_outside_uv_projects(
            &inside_output,
            std::slice::from_ref(&project_id),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("planned output is inside an active uv project"),
            "{error}"
        );
        std::fs::create_dir(temp.path().join("other")).unwrap();
        super::ensure_output_outside_uv_projects(
            &temp.path().join("other/out.bin"),
            std::slice::from_ref(&project_id),
        )
        .unwrap();

        let error = super::validate_builder_write_destinations(&plan, false).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("uv builds require a Linux x86_64 host"),
            "{error}"
        );
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn run_uv_builder_rejects_symlinked_entry_escaping_project() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let outside = temp.path().join("outside.py");
        std::fs::write(&outside, b"").unwrap();
        symlink("../outside.py", project.join("escape.py")).unwrap();
        let scratch = temp.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let executable = temp.path().join("uv");
        let marker = temp.path().join("marker");
        std::fs::write(
            &executable,
            format!("#!/bin/sh\n: > '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (mut builder, artifact) = fixture("uv", None, None, None);
        builder.entry = Some("escape.py".into());
        builder.uv = Some(super::UvBuilder {
            project,
            executable,
            python: temp.path().join("python"),
        });
        let result =
            super::run_uv_builder(&builder, &artifact, &temp.path().join("out.bin"), &scratch);
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("uv entry must be a file inside the project"),
            "{error}"
        );
        assert!(!marker.exists());
    }

    #[cfg(windows)]
    #[test]
    fn legacy_output_identity_tracks_unresolved_components_after_parent_dir() {
        let temp = tempfile::tempdir().unwrap();
        let existing = temp.path().join("non-ascii-é");
        std::fs::create_dir(&existing).unwrap();

        let output = existing.join("missing").join("..").join("out");
        let identity = super::legacy_output_identity(&output).unwrap();
        assert!(identity.ends_with("OUT"), "{identity:?}");

        let missing_non_ascii = temp.path().join("non-ascii-missing-ı");
        let error = super::legacy_output_identity(&missing_non_ascii).unwrap_err();
        assert!(
            error.to_string().contains("non-ASCII characters"),
            "{error}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn existing_input_identity_matches_output_identity_case_insensitively() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("CaseSensitiveName.txt");
        std::fs::write(&file, b"data").unwrap();
        for matrix in [false, true] {
            let differently_cased = temp.path().join("casesensitivename.TXT");
            assert_eq!(
                super::input_identity(&file, matrix).unwrap(),
                super::output_identity(&differently_cased, matrix).unwrap()
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn output_path_allows_sealed_root_symlink_but_rejects_user_symlinks() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let descendant = temp.path().join("descendant");
        assert!(super::reject_symlink_output_components(&descendant).is_ok());
        assert!(
            super::reject_symlink_output_components(Path::new(
                "/tmp/vaelpack-nonexistent-test-descendant"
            ))
            .is_ok()
        );
        assert!(
            super::reject_symlink_output_components(Path::new(
                "/etc/vaelpack-nonexistent-test-descendant"
            ))
            .is_ok()
        );
        assert!(
            super::reject_symlink_output_components(Path::new(
                "/var/vaelpack-nonexistent-test-descendant"
            ))
            .is_ok()
        );

        let target = temp.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let user_symlink = temp.path().join("user-link");
        symlink(&target, &user_symlink).unwrap();

        let parent_symlink_path = user_symlink.join("output");
        let error = super::reject_symlink_output_components(&parent_symlink_path).unwrap_err();
        assert_eq!(error.to_string(), "symlink in output path is unsupported");

        let final_symlink_path = temp.path().join("final-link");
        symlink(&target, &final_symlink_path).unwrap();
        let error = super::reject_symlink_output_components(&final_symlink_path).unwrap_err();
        assert_eq!(error.to_string(), "symlink in output path is unsupported");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uv_pipe_setup_failure_reaps_the_direct_child() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        assert!(super::capture_uv_child(&mut child).is_err());
        assert!(child.try_wait().unwrap().is_some());
    }

    // The read-error branch cannot be induced reliably through a real pipe.
    #[cfg(target_os = "linux")]
    #[test]
    fn uv_unreachable_pipe_read_failure_marks_capture_incomplete() {
        struct BrokenPipe;
        impl std::io::Read for BrokenPipe {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic read error"))
            }
        }
        let mut pipe = Some(BrokenPipe);
        let mut bytes = Vec::new();
        let mut incomplete = false;
        assert!(!super::drain_uv_pipe(
            &mut pipe,
            &mut bytes,
            &mut incomplete
        ));
        assert!(incomplete);
        assert!(pipe.is_none());
    }
    use super::{
        Artifact, Builder, Error, Target, cargo_executable_from_messages, cargo_matrix_target,
        cc_build_host_supported, collect_builder_output, dotnet_output_dir,
        parse_cargo_target_directory,
    };
    use std::{fs, io::Write, path::Path};

    // The other host branches cannot be reached through the public API on this host.
    #[test]
    fn cc_build_host_guard_covers_unreachable_platforms() {
        assert!(cc_build_host_supported("linux", "x86_64"));
        assert!(!cc_build_host_supported("linux", "aarch64"));
        assert!(!cc_build_host_supported("macos", "x86_64"));
        assert!(!cc_build_host_supported("windows", "x86_64"));
    }

    #[test]
    fn cargo_mapping_rejects_unknown_abi_and_platform() {
        let mut target = Target {
            os: "windows".into(),
            arch: "aarch64".into(),
            abi: None,
        };
        assert_eq!(
            cargo_matrix_target(&target).unwrap(),
            "aarch64-pc-windows-msvc"
        );
        target.abi = Some("gnu".into());
        assert!(cargo_matrix_target(&target).is_err());
        target.abi = None;
        target.os = "other".into();
        assert!(cargo_matrix_target(&target).is_err());
    }

    #[test]
    fn cargo_messages_choose_binary_and_reject_ambiguity() {
        let mut file = tempfile::tempfile().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("different.exe");
        let script = serde_json::json!({"reason":"compiler-artifact","target":{"kind":["custom-build"]},"executable":dir.path().join("build-script")});
        let binary = serde_json::json!({"reason":"compiler-artifact","target":{"kind":["bin"]},"executable":path});
        writeln!(file, "{script}\n{binary}").unwrap();
        assert_eq!(cargo_executable_from_messages(&mut file).unwrap(), path);
        writeln!(file, "{binary}").unwrap();
        assert!(cargo_executable_from_messages(&mut file).is_err());
    }

    fn fixture(
        tool: &str,
        manifest: Option<&str>,
        package: Option<&str>,
        target: Option<&str>,
    ) -> (Builder, Artifact) {
        let builder = Builder {
            tool: tool.into(),
            argv: None,
            manifest_path: manifest.map(str::to_owned),
            package: package.map(str::to_owned),
            target: target.map(str::to_owned),
            out: None,
            entry: None,
            dir: None,
            sources: vec![],
            uv: None,
            ruby: None,
            env: std::collections::BTreeMap::new(),
            flags: vec![],
            script_hook: None,
        };
        let artifact = Artifact {
            id: "fallback".into(),
            path: "binary".into(),
            deb_architecture: None,
            deb_architectures: std::collections::HashMap::new(),
            deb_target_neutral: false,
            rpm_architecture: None,
            rpm_architectures: std::collections::HashMap::new(),
            rpm_target_neutral: false,
            pacman_architecture: None,
            pacman_architectures: std::collections::HashMap::new(),
            pacman_target_neutral: false,
            npm_os: None,
            npm_cpu: None,
            npm_platforms: std::collections::HashMap::new(),
            matrix: false,
            target: None,
            rebuild: false,
            build: None,
        };
        (builder, artifact)
    }
    fn executable(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.into()
        }
    }
    #[test]
    fn cargo_metadata_target_directory_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("different-workspace-target");
        let json = serde_json::json!({"target_directory": target, "workspace_root": dir.path().join("other")}).to_string();
        let parsed = parse_cargo_target_directory(&json).unwrap();
        let release = parsed.join("release");
        fs::create_dir_all(&release).unwrap();
        fs::write(release.join(executable("app")), b"metadata fixture").unwrap();
        let output = dir.path().join("pipeline");
        let (builder, artifact) = fixture("cargo", Some("member/Cargo.toml"), Some("app"), None);
        collect_builder_output(&builder, &artifact, &output, dir.path(), Some(&parsed)).unwrap();
        assert_eq!(fs::read(output).unwrap(), b"metadata fixture");
        assert!(parse_cargo_target_directory("{}").is_err());
    }
    #[test]
    fn cargo_output_is_copied_and_missing_path_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let release = workspace.join("target").join("release");
        fs::create_dir_all(&release).unwrap();
        let source = release.join(executable("app"));
        fs::write(&source, b"cargo fixture").unwrap();
        let output = dir.path().join("pipeline");
        let (builder, artifact) = fixture("cargo", Some("workspace/Cargo.toml"), Some("app"), None);
        collect_builder_output(
            &builder,
            &artifact,
            &output,
            dir.path(),
            Some(&workspace.join("target")),
        )
        .unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"cargo fixture");
        fs::remove_file(&source).unwrap();
        let error = collect_builder_output(
            &builder,
            &artifact,
            &output,
            dir.path(),
            Some(&workspace.join("target")),
        )
        .unwrap_err();
        assert!(format!("{error:?}").contains(&format!("{source:?}")));
        assert!(matches!(error, Error::MissingOutput { path, .. } if path == source));
    }
    #[test]
    fn cargo_target_and_name_fallbacks_are_copied() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("project");
        let release = workspace.join("target").join("triple").join("release");
        fs::create_dir_all(&release).unwrap();
        fs::write(release.join(executable("project")), b"target fixture").unwrap();
        let (builder, artifact) =
            fixture("cargo", Some("project/Cargo.toml"), None, Some("triple"));
        let output = dir.path().join("pipeline");
        collect_builder_output(
            &builder,
            &artifact,
            &output,
            dir.path(),
            Some(&workspace.join("target")),
        )
        .unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"target fixture");
        let release = dir.path().join("target/release");
        fs::create_dir_all(&release).unwrap();
        fs::write(release.join(executable("fallback")), b"fallback fixture").unwrap();
        let (builder, artifact) = fixture("cargo", None, None, None);
        collect_builder_output(
            &builder,
            &artifact,
            &output,
            dir.path(),
            Some(&dir.path().join("target")),
        )
        .unwrap();
        assert_eq!(fs::read(output).unwrap(), b"fallback fixture");
    }
    #[test]
    fn dotnet_copies_named_executable_and_reports_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("pipeline");
        let publish = dotnet_output_dir(&output).unwrap();
        fs::create_dir_all(&publish).unwrap();
        fs::write(publish.join(executable("app")), b"dotnet fixture").unwrap();
        let (builder, artifact) = fixture("dotnet", Some("app.csproj"), None, None);
        collect_builder_output(&builder, &artifact, &output, dir.path(), None).unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"dotnet fixture");
        fs::remove_file(publish.join(executable("app"))).unwrap();
        let error =
            collect_builder_output(&builder, &artifact, &output, Path::new("."), None).unwrap_err();
        let expected = publish.join(executable("app"));
        assert!(format!("{error:?}").contains(&format!("{expected:?}")));
        assert!(matches!(error, Error::MissingOutput { path, .. } if path == expected));
    }
}
