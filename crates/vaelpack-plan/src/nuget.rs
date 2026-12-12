//! Local .NET tool packaging for an explicitly configured console project.
use crate::{Error, NugetMetadata, Package, Plan, io, is_symlink_or_reparse};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use serde::Deserialize;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};
use zip::ZipArchive;

const MAX_PROJECT_BYTES: u64 = 1024 * 1024;
const MAX_ASSETS_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PROJECT_TRAVERSAL_ENTRIES: usize = 16_384;
const MAX_PROJECT_TRAVERSAL_DEPTH: usize = 32;
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PACKAGE_ENTRIES: usize = 4096;
const MAX_PACKAGE_ENTRY_NAME_BYTES: usize = 4096;
const MAX_NUSPEC_BYTES: u64 = 1024 * 1024;
const MAX_TOOL_SETTINGS_BYTES: u64 = 64 * 1024;
const MAX_RUNTIMECONFIG_BYTES: u64 = 64 * 1024;
const EOCD_MIN_BYTES: usize = 22;
const EOCD_MAX_COMMENT_BYTES: usize = 0xFFFF;
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_LOCATOR_BYTES: usize = 20;
const CENTRAL_HEADER_BYTES: usize = 46;
const LOCAL_HEADER_BYTES: usize = 30;
const CENTRAL_DIRECTORY_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_FILE_HEADER_SIGNATURE: u32 = 0x0403_4b50;
const MAX_CENTRAL_EXTRA_BYTES: usize = 4096;
const MAX_CENTRAL_COMMENT_BYTES: usize = 4096;
// zip 2.6.1 starts its backward EOCD search with this window. Permit exactly
// that first window; any further backward seek is rejected until construction
// succeeds.
const ZIP_READER_WINDOW_BYTES: u64 = 2048;
const ZIP_READER_WINDOW_STEP: u64 = ZIP_READER_WINDOW_BYTES - 3;
const IMPLICIT_FILES: [&str; 4] = [
    "Directory.Build.props",
    "Directory.Build.targets",
    "Directory.Packages.props",
    "global.json",
];
const UNSUPPORTED_ELEMENTS: [&[u8]; 10] = [
    b"Import",
    b"ImportGroup",
    b"Sdk",
    b"Choose",
    b"When",
    b"Otherwise",
    b"Target",
    b"UsingTask",
    b"ProjectExtensions",
    b"ProjectReference",
];
const PROPERTY_NAMES: [(&[u8], &str); 28] = [
    (b"PackAsTool", "PackAsTool"),
    (b"ToolCommandName", "ToolCommandName"),
    (b"OutputType", "OutputType"),
    (b"TargetFramework", "TargetFramework"),
    (b"TargetFrameworks", "TargetFrameworks"),
    (b"PackageId", "PackageId"),
    (b"Version", "Version"),
    (b"PackageVersion", "PackageVersion"),
    (b"IsPackable", "IsPackable"),
    (b"AssemblyName", "AssemblyName"),
    (b"RuntimeIdentifier", "RuntimeIdentifier"),
    (b"RuntimeIdentifiers", "RuntimeIdentifiers"),
    (b"BaseIntermediateOutputPath", "BaseIntermediateOutputPath"),
    (b"BaseOutputPath", "BaseOutputPath"),
    (
        b"MSBuildProjectExtensionsPath",
        "MSBuildProjectExtensionsPath",
    ),
    (b"RestorePackagesPath", "RestorePackagesPath"),
    (b"RestoreOutputPath", "RestoreOutputPath"),
    (b"ProjectAssetsFile", "ProjectAssetsFile"),
    (b"PublishDir", "PublishDir"),
    (b"OutputPath", "OutputPath"),
    (b"IntermediateOutputPath", "IntermediateOutputPath"),
    (b"NuspecOutputPath", "NuspecOutputPath"),
    (b"PackageOutputPath", "PackageOutputPath"),
    (b"GeneratePackageOnBuild", "GeneratePackageOnBuild"),
    (b"SelfContained", "SelfContained"),
    (b"PublishSingleFile", "PublishSingleFile"),
    (b"DirectoryBuildPropsPath", "DirectoryBuildPropsPath"),
    (b"DirectoryBuildTargetsPath", "DirectoryBuildTargetsPath"),
];

#[derive(Debug, Default)]
struct Declarations {
    values: BTreeMap<&'static str, String>,
    has_package_reference: bool,
    has_package_download: bool,
}

impl Declarations {
    fn set(&mut self, name: &'static str, value: String) -> Result<(), Error> {
        if self.values.insert(name, value).is_some() {
            return Err("nuget project declares a property more than once".into());
        }
        Ok(())
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
}

#[derive(Debug)]
struct ProjectInfo {
    project: PathBuf,
    directory: PathBuf,
    command: String,
    framework: String,
    assembly: String,
    packages: Option<PathBuf>,
}

#[derive(Debug, Default)]
struct ProjectFiles {
    #[cfg(unix)]
    identities: std::collections::HashSet<(u64, u64)>,
    #[cfg(not(unix))]
    paths: Vec<PathBuf>,
}

impl ProjectFiles {
    fn insert(&mut self, path: &Path, metadata: &fs::Metadata) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = path;
            self.identities.insert((metadata.dev(), metadata.ino()));
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            self.paths.push(path.to_owned());
        }
    }

    #[cfg(unix)]
    fn aliases(&self, _output: &Path, metadata: &fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.identities.contains(&(metadata.dev(), metadata.ino()))
    }

    #[cfg(not(unix))]
    fn aliases(&self, output: &Path, _metadata: &fs::Metadata) -> Result<bool, Error> {
        for path in &self.paths {
            if same_file::is_same_file(output, path)
                .map_err(|error| io("cannot compare nuget project file", path, error))?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn tracked(name: &[u8]) -> Option<&'static str> {
    PROPERTY_NAMES
        .iter()
        .find(|(key, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, canonical)| *canonical)
}

fn local_name(name: &str) -> &[u8] {
    let bytes = name.as_bytes();
    bytes.rsplit(|byte| *byte == b':').next().unwrap_or(bytes)
}

fn unsupported_element(name: &[u8]) -> bool {
    UNSUPPORTED_ELEMENTS
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn is_item(name: &[u8], expected: &[u8]) -> bool {
    name.eq_ignore_ascii_case(expected)
}

fn attribute_value(element: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, Error> {
    for attribute in element.attributes() {
        let attribute =
            attribute.map_err(|_| Error::Invalid("invalid nuget project XML".into()))?;
        if local_name(attribute.key.as_ref()).eq_ignore_ascii_case(name) {
            let value = attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|_| Error::Invalid("invalid nuget project XML".into()))?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

fn has_condition(element: &BytesStart<'_>) -> Result<bool, Error> {
    Ok(attribute_value(element, b"Condition")?.is_some())
}

fn check_root(root_seen: &mut bool, element: &BytesStart<'_>, local: &[u8]) -> Result<(), Error> {
    if local == b"Project" {
        if *root_seen {
            return Err("nuget project has multiple roots".into());
        }
        let sdk =
            attribute_value(element, b"Sdk")?.ok_or("nuget project must use Microsoft.NET.Sdk")?;
        if !sdk.eq_ignore_ascii_case("Microsoft.NET.Sdk") {
            return Err("nuget project must use Microsoft.NET.Sdk".into());
        }
        *root_seen = true;
    } else if !*root_seen {
        return Err("invalid nuget project root".into());
    }
    Ok(())
}

fn direct_property(
    stack: &[(Vec<u8>, bool)],
    local: &[u8],
    is_conditional: bool,
) -> Result<Option<&'static str>, Error> {
    if stack.len() == 2
        && stack[0].0 == b"Project"
        && stack[1].0 == b"PropertyGroup"
        && let Some(name) = tracked(local)
    {
        if stack[1].1 || is_conditional {
            return Err("nuget project properties must not be conditional".into());
        }
        return Ok(Some(name));
    }
    Ok(None)
}

fn declarations(source: &str) -> Result<Declarations, Error> {
    let mut reader = Reader::from_str(source);
    let mut declarations = Declarations::default();
    // Each frame is the local element name and whether it carries a condition.
    let mut stack: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut current: Option<(&'static str, String)> = None;
    let mut root_seen = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                if current.is_some() {
                    return Err("invalid nuget project property".into());
                }
                let local = local_name(element.name().as_ref()).to_vec();
                if unsupported_element(&local) {
                    return Err("nuget project uses an unsupported MSBuild construct".into());
                }
                declarations.has_package_reference |= is_item(&local, b"PackageReference");
                declarations.has_package_download |= is_item(&local, b"PackageDownload");
                let is_conditional = has_condition(&element)?;
                check_root(&mut root_seen, &element, &local)?;
                if let Some(name) = direct_property(&stack, &local, is_conditional)? {
                    current = Some((name, String::new()));
                }
                stack.push((local, is_conditional));
            }
            Ok(Event::Empty(element)) => {
                if current.is_some() {
                    return Err("invalid nuget project property".into());
                }
                let local = local_name(element.name().as_ref()).to_vec();
                if unsupported_element(&local) {
                    return Err("nuget project uses an unsupported MSBuild construct".into());
                }
                declarations.has_package_reference |= is_item(&local, b"PackageReference");
                declarations.has_package_download |= is_item(&local, b"PackageDownload");
                let is_conditional = has_condition(&element)?;
                check_root(&mut root_seen, &element, &local)?;
                if let Some(name) = direct_property(&stack, &local, is_conditional)? {
                    declarations.set(name, String::new())?;
                }
            }
            Ok(Event::Text(text)) => {
                if let Some((_, value)) = &mut current {
                    value.push_str(&text.xml10_content());
                }
            }
            Ok(Event::CData(text)) => {
                if let Some((_, value)) = &mut current {
                    value.push_str(&text.xml10_content());
                }
            }
            Ok(Event::End(element)) => {
                let local = local_name(element.name().as_ref()).to_vec();
                let Some((expected, _)) = stack.pop() else {
                    return Err("invalid nuget project XML".into());
                };
                if expected != local {
                    return Err("invalid nuget project XML".into());
                }
                if let Some((name, value)) = current.take() {
                    if !name.as_bytes().eq_ignore_ascii_case(&local) {
                        return Err("invalid nuget project property".into());
                    }
                    declarations.set(name, value.trim().to_owned())?;
                }
            }
            Ok(Event::Eof) => break,
            Ok(Event::DocType(_)) => {
                return Err("nuget project must not contain a doctype".into());
            }
            Ok(_) => {}
            Err(_) => return Err("invalid nuget project XML".into()),
        }
    }
    if !root_seen || !stack.is_empty() || current.is_some() {
        return Err("invalid nuget project".into());
    }
    Ok(declarations)
}

fn valid_package_id(value: &str) -> bool {
    if value.is_empty() || value.len() > 100 {
        return false;
    }
    let mut first = true;
    let mut separator = false;
    for byte in value.bytes() {
        if first {
            if !(byte.is_ascii_alphanumeric() || byte == b'_') {
                return false;
            }
            first = false;
        } else if byte.is_ascii_alphanumeric() || byte == b'_' {
            separator = false;
        } else if byte == b'.' || byte == b'-' {
            if separator {
                return false;
            }
            separator = true;
        } else {
            return false;
        }
    }
    !separator
}

fn valid_version(value: &str) -> bool {
    let parts: Vec<_> = value.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && (part.len() == 1 || !part.starts_with('0'))
                && part.len() <= 9
                && part.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && !value.starts_with('-')
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        && !value.ends_with('.')
        && !value.ends_with('-')
}

fn numeric_version_component(value: &str) -> Option<u64> {
    if value.is_empty()
        || value.len() > 9
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}

// Parses the major/minor pair of a supported application target framework. A
// platform suffix such as `-windows10.0.19041.0` is allowed after the version.
fn target_framework_version(value: &str) -> Option<(u64, u64)> {
    let rest = value
        .strip_prefix("netcoreapp")
        .or_else(|| value.strip_prefix("net"))?;
    let (version, platform) = rest
        .split_once('-')
        .map_or((rest, None), |(v, p)| (v, Some(p)));
    if platform.is_some_and(|platform| {
        platform.is_empty()
            || !platform
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
    }) {
        return None;
    }
    let (major, minor) = version.split_once('.')?;
    if minor.contains('.') {
        return None;
    }
    Some((
        numeric_version_component(major)?,
        numeric_version_component(minor)?,
    ))
}

// Only a fully numeric three-component stable version is accepted. Prerelease
// and build suffixes are rejected because the matching host has not been
// established for them.
fn framework_version(value: &str) -> Option<(u64, u64)> {
    let mut parts = value.split('.');
    let major = numeric_version_component(parts.next()?)?;
    let minor = numeric_version_component(parts.next()?)?;
    numeric_version_component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeConfig {
    #[serde(rename = "runtimeOptions")]
    runtime_options: RuntimeOptions,
}

#[derive(Debug, Deserialize)]
struct RuntimeOptions {
    tfm: Option<String>,
    framework: Option<RuntimeFramework>,
    frameworks: Option<serde_json::Value>,
    #[serde(rename = "includedFrameworks")]
    included_frameworks: Option<serde_json::Value>,
    #[serde(rename = "runtimeIdentifier")]
    runtime_identifier: Option<serde_json::Value>,
    #[serde(flatten)]
    _rest: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeFramework {
    name: Option<String>,
    version: Option<String>,
}

fn read_archive_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    what: &'static str,
) -> Result<Vec<u8>, Error> {
    let entry = archive
        .by_name(name)
        .map_err(|_| Error::Invalid(format!("nuget package {what} is missing")))?;
    if entry.is_dir() {
        return Err(format!("nuget package {what} is not a file").into());
    }
    if entry.size() > limit {
        return Err(format!("nuget package {what} is too large").into());
    }
    let mut data = Vec::new();
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(|error| io("cannot read nuget package", Path::new("package"), error))?;
    if data.len() as u64 > limit {
        return Err(format!("nuget package {what} is too large").into());
    }
    Ok(data)
}

fn read_archive_text<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    what: &'static str,
) -> Result<String, Error> {
    let data = read_archive_entry(archive, name, limit, what)?;
    String::from_utf8(data).map_err(|_| Error::Invalid(format!("invalid nuget package {what}")))
}

// Accepts only a single framework-dependent `Microsoft.NETCore.App` runtime
// whose target framework matches the project and whose fully validated stable
// numeric three-component version has the same major and minor components.
// Prerelease, build-suffixed, and non-three-component versions are rejected.
fn validate_runtime_config(bytes: &[u8], expected_tfm: &str) -> Result<(), Error> {
    let config: RuntimeConfig = serde_json::from_slice(bytes)
        .map_err(|_| Error::Invalid("invalid nuget package runtime configuration".into()))?;
    let options = config.runtime_options;
    if options.included_frameworks.is_some() {
        return Err("nuget package runtime configuration is not framework-dependent".into());
    }
    if options.frameworks.is_some() {
        return Err("nuget package runtime configuration declares multiple frameworks".into());
    }
    if options.runtime_identifier.is_some() {
        return Err("nuget package runtime configuration declares a runtime identifier".into());
    }
    let tfm = options
        .tfm
        .as_deref()
        .ok_or("nuget package runtime configuration has no target framework")?;
    if tfm != expected_tfm {
        return Err(
            "nuget package runtime configuration target framework does not match the project"
                .into(),
        );
    }
    let expected = target_framework_version(expected_tfm).ok_or("invalid nuget TargetFramework")?;
    let framework = options
        .framework
        .as_ref()
        .ok_or("nuget package runtime configuration is not framework-dependent")?;
    match framework.name.as_deref() {
        Some("Microsoft.NETCore.App") => {}
        Some(_) => {
            return Err(
                "nuget package runtime configuration declares an unsupported framework".into(),
            );
        }
        None => {
            return Err("nuget package runtime configuration has no framework name".into());
        }
    }
    let version = framework
        .version
        .as_deref()
        .ok_or("nuget package runtime configuration has no framework version")?;
    let declared = framework_version(version)
        .ok_or("invalid nuget package runtime configuration framework version")?;
    if declared != expected {
        return Err("nuget package runtime configuration framework version is incompatible".into());
    }
    Ok(())
}

fn reject_symlink_components(path: &Path) -> Result<(), Error> {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|error| io("cannot inspect working directory", Path::new("."), error))?
            .join(path)
    };
    let components: Vec<_> = absolute.components().collect();
    let mut prefix = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(_) | Component::RootDir => prefix.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !prefix.pop() {
                    return Err("invalid nuget project path".into());
                }
            }
            Component::Normal(name) => {
                prefix.push(name);
                match fs::symlink_metadata(&prefix) {
                    Ok(metadata) => {
                        if is_symlink_or_reparse(&metadata) {
                            return Err(
                                "nuget project path contains a symlink or reparse point".into()
                            );
                        }
                        if index + 1 < components.len() && !metadata.is_dir() {
                            return Err("nuget project path crosses a non-directory".into());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) => {
                        return Err(io("cannot inspect nuget project path", &prefix, error));
                    }
                }
            }
        }
    }
    Ok(())
}

fn validate_project_file(path: &Path) -> Result<(PathBuf, PathBuf), Error> {
    if path.extension().and_then(OsStr::to_str) != Some("csproj") {
        return Err("nuget project must be a .csproj file".into());
    }
    reject_symlink_components(path)?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io("cannot inspect nuget project", path, error))?;
    if is_symlink_or_reparse(&metadata) {
        return Err("nuget project must not be a symlink or reparse point".into());
    }
    if !metadata.is_file() {
        return Err("nuget project must be a regular file".into());
    }
    if metadata.len() > MAX_PROJECT_BYTES {
        return Err("nuget project is too large".into());
    }
    let project =
        fs::canonicalize(path).map_err(|error| io("cannot resolve nuget project", path, error))?;
    let directory = project
        .parent()
        .ok_or("invalid nuget project path")?
        .to_owned();
    Ok((project, directory))
}

fn reject_implicit_imports(directory: &Path) -> Result<(), Error> {
    for ancestor in directory.ancestors() {
        for name in IMPLICIT_FILES {
            let path = ancestor.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => return Err(format!("nuget project has unsupported {name}").into()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(io(
                        "cannot inspect nuget project configuration",
                        Path::new("configuration"),
                        error,
                    ));
                }
            }
        }
    }
    Ok(())
}

fn executable(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() {
        return Err("nuget executable must be an absolute path".into());
    }
    if !matches!(
        path.file_name().and_then(OsStr::to_str),
        Some("dotnet" | "dotnet.exe")
    ) {
        return Err("nuget executable must be named dotnet".into());
    }
    let metadata = fs::metadata(path)
        .map_err(|error| io("cannot inspect dotnet host", Path::new("dotnet"), error))?;
    if !metadata.is_file() {
        return Err("nuget executable must be a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err("nuget executable must be executable".into());
        }
    }
    Ok(())
}

fn reject_unsupported_properties(declarations: &Declarations) -> Result<(), Error> {
    for name in [
        "TargetFrameworks",
        "RuntimeIdentifier",
        "RuntimeIdentifiers",
        "BaseIntermediateOutputPath",
        "BaseOutputPath",
        "MSBuildProjectExtensionsPath",
        "RestorePackagesPath",
        "RestoreOutputPath",
        "ProjectAssetsFile",
        "PublishDir",
        "OutputPath",
        "IntermediateOutputPath",
        "NuspecOutputPath",
        "PackageOutputPath",
        "DirectoryBuildPropsPath",
        "DirectoryBuildTargetsPath",
    ] {
        if declarations.value(name).is_some() {
            return Err(format!("nuget project declares unsupported {name}").into());
        }
    }
    for name in [
        "GeneratePackageOnBuild",
        "SelfContained",
        "PublishSingleFile",
    ] {
        if declarations
            .value(name)
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        {
            return Err(format!("nuget project declares unsupported {name}=true").into());
        }
    }
    Ok(())
}

fn validate_declarations(
    plan: &Plan,
    metadata: &NugetMetadata,
    declarations: &Declarations,
    project_stem: &str,
) -> Result<(String, String, String), Error> {
    let pack_as_tool = declarations
        .value("PackAsTool")
        .ok_or("nuget project must declare PackAsTool=true")?;
    if !pack_as_tool.eq_ignore_ascii_case("true") {
        return Err("nuget project must declare PackAsTool=true".into());
    }
    let output_type = declarations
        .value("OutputType")
        .ok_or("nuget project must declare OutputType=Exe")?;
    if !output_type.eq_ignore_ascii_case("exe") {
        return Err("nuget project must declare OutputType=Exe".into());
    }
    let target_framework = declarations
        .value("TargetFramework")
        .ok_or("nuget project must declare exactly one TargetFramework")?;
    if target_framework.is_empty()
        || target_framework
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte == b'/')
        || target_framework_version(target_framework).is_none()
    {
        return Err("invalid nuget TargetFramework".into());
    }
    reject_unsupported_properties(declarations)?;
    let package_id = declarations
        .value("PackageId")
        .ok_or("nuget project must declare PackageId")?;
    if package_id != metadata.package_id {
        return Err("nuget project PackageId does not match package_id".into());
    }
    let version = declarations
        .value("Version")
        .ok_or("nuget project must declare Version")?;
    if version != plan.project.version {
        return Err("nuget project Version does not match the plan version".into());
    }
    if let Some(package_version) = declarations.value("PackageVersion")
        && package_version != plan.project.version
    {
        return Err("nuget project PackageVersion does not match the plan version".into());
    }
    if let Some(is_packable) = declarations.value("IsPackable")
        && !is_packable.eq_ignore_ascii_case("true")
    {
        return Err("nuget project must be packable".into());
    }
    let command = declarations
        .value("ToolCommandName")
        .ok_or("nuget project must declare ToolCommandName")?;
    if !valid_component(command) {
        return Err("invalid nuget ToolCommandName".into());
    }
    let assembly = declarations.value("AssemblyName").unwrap_or(project_stem);
    if !valid_component(assembly) {
        return Err("invalid nuget AssemblyName".into());
    }
    if (declarations.has_package_reference || declarations.has_package_download)
        && metadata.packages.is_none()
    {
        return Err(
            "nuget project with PackageReference or PackageDownload requires packages".into(),
        );
    }
    Ok((
        command.to_owned(),
        target_framework.to_owned(),
        assembly.to_owned(),
    ))
}

fn validate_assets(directory: &Path, metadata: &NugetMetadata) -> Result<Option<PathBuf>, Error> {
    let assets = directory.join("obj/project.assets.json");
    let assets_metadata = fs::symlink_metadata(&assets).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Invalid("nuget project must be restored before packaging".into())
        } else {
            io(
                "cannot inspect nuget project assets",
                Path::new("assets"),
                error,
            )
        }
    })?;
    if is_symlink_or_reparse(&assets_metadata) {
        return Err("nuget project assets must not be a symlink or reparse point".into());
    }
    if !assets_metadata.is_file() {
        return Err("nuget project assets must be a regular file".into());
    }
    if assets_metadata.len() > MAX_ASSETS_BYTES {
        return Err("nuget project assets are too large".into());
    }
    let Some(packages) = &metadata.packages else {
        return Ok(None);
    };
    if !packages.is_absolute() {
        return Err("nuget packages must be an absolute path".into());
    }
    let packages_metadata = fs::symlink_metadata(packages).map_err(|error| {
        io(
            "cannot inspect nuget packages",
            Path::new("packages"),
            error,
        )
    })?;
    if is_symlink_or_reparse(&packages_metadata) {
        return Err("nuget packages must not be a symlink or reparse point".into());
    }
    if !packages_metadata.is_dir() {
        return Err("nuget packages must be a directory".into());
    }
    let packages = fs::canonicalize(packages).map_err(|error| {
        io(
            "cannot resolve nuget packages",
            Path::new("packages"),
            error,
        )
    })?;
    if crate::canonical_identity(&packages).starts_with(crate::canonical_identity(directory)) {
        return Err("nuget packages must be outside the project directory".into());
    }
    let assets_text = fs::read_to_string(&assets).map_err(|error| {
        io(
            "cannot read nuget project assets",
            Path::new("assets"),
            error,
        )
    })?;
    let value: serde_json::Value = serde_json::from_str(&assets_text)
        .map_err(|_| Error::Invalid("invalid nuget project assets".into()))?;
    let folders = value
        .get("packageFolders")
        .and_then(serde_json::Value::as_object)
        .ok_or("invalid nuget project assets")?;
    let matches = folders.keys().any(|folder| {
        fs::canonicalize(folder).is_ok_and(|path| path == packages)
            && same_file::is_same_file(folder, &packages).unwrap_or(false)
    });
    if !matches {
        return Err("nuget packages do not match the project restore assets".into());
    }
    Ok(Some(packages))
}

fn project_stem(project: &Path) -> Result<&str, Error> {
    project
        .file_stem()
        .and_then(OsStr::to_str)
        .ok_or_else(|| Error::Invalid("invalid nuget project name".into()))
}

fn validate(plan: &Plan, package: &Package) -> Result<ProjectInfo, Error> {
    if !package.artifacts.is_empty() {
        return Err("nuget packages require no artifacts".into());
    }
    if package.target.is_some() {
        return Err("nuget packages do not support matrix targets".into());
    }
    let metadata = package.nuget.as_ref().ok_or("nuget requires metadata")?;
    if !valid_package_id(&metadata.package_id) {
        return Err("invalid nuget package id".into());
    }
    if !valid_version(&plan.project.version) {
        return Err("nuget version must be numeric major.minor.patch".into());
    }
    executable(&metadata.executable)?;
    let (project, directory) = validate_project_file(&metadata.project)?;
    reject_implicit_imports(&directory)?;
    let source = fs::read_to_string(&project)
        .map_err(|error| io("cannot read nuget project", &project, error))?;
    let declarations = declarations(&source)?;
    let (command, framework, assembly) =
        validate_declarations(plan, metadata, &declarations, project_stem(&project)?)?;
    let packages = validate_assets(&directory, metadata)?;
    let destination = plan.dist.join(format!(
        "{}.{}.nupkg",
        metadata.package_id, plan.project.version
    ));
    let destination_identity = crate::output_identity(&destination, false)?;
    if destination_identity == crate::input_identity(&project, false)? {
        return Err("nuget output aliases the project file".into());
    }
    if fs::metadata(&destination).is_ok()
        && same_file::is_same_file(&destination, &project)
            .map_err(|error| io("cannot compare nuget output", &destination, error))?
    {
        return Err("nuget output aliases the project file".into());
    }
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err("nuget output already exists".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io("cannot inspect nuget output", &destination, error)),
    }
    Ok(ProjectInfo {
        project,
        directory,
        command,
        framework,
        assembly,
        packages,
    })
}

fn project_roots(plan: &Plan) -> Result<Vec<(PathBuf, PathBuf)>, Error> {
    let mut roots = Vec::new();
    for package in &plan.packages {
        if package.format == "nuget" {
            let info = validate(plan, package)?;
            roots.push((info.directory, info.project));
        }
    }
    Ok(roots)
}

pub(crate) fn validate_packages(plan: &Plan) -> Result<(), Error> {
    for package in &plan.packages {
        if package.format != "nuget" {
            if package.nuget.is_some() {
                return Err("nuget metadata requires nuget format".into());
            }
            continue;
        }
        validate(plan, package)?;
    }
    Ok(())
}

fn collect_project_files(root: &Path) -> Result<ProjectFiles, Error> {
    let mut files = ProjectFiles::default();
    let mut entries = 0;
    walk_project(&mut files, root, 0, &mut entries)?;
    Ok(files)
}

fn walk_project(
    files: &mut ProjectFiles,
    directory: &Path,
    depth: usize,
    entries: &mut usize,
) -> Result<(), Error> {
    if depth > MAX_PROJECT_TRAVERSAL_DEPTH {
        return Err("nuget project traversal exceeds the depth bound".into());
    }
    for entry in fs::read_dir(directory)
        .map_err(|error| io("cannot inspect nuget project", directory, error))?
    {
        let entry = entry.map_err(|error| io("cannot inspect nuget project", directory, error))?;
        *entries += 1;
        if *entries > MAX_PROJECT_TRAVERSAL_ENTRIES {
            return Err("nuget project traversal exceeds the entry bound".into());
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| io("cannot inspect nuget project", &path, error))?;
        if is_symlink_or_reparse(&metadata) {
            return Err("nuget project contains a symlink or reparse point".into());
        }
        if metadata.is_dir() {
            walk_project(files, &path, depth + 1, entries)?;
        } else if metadata.is_file() {
            files.insert(&path, &metadata);
        } else {
            return Err("nuget project contains an unsupported file type".into());
        }
    }
    Ok(())
}

/// Rejects every planned write under a `NuGet` project root before any builder runs.
pub(crate) fn validate_writes(plan: &Plan) -> Result<(), Error> {
    let roots = project_roots(plan)?;
    if roots.is_empty() {
        return Ok(());
    }
    let temp = fs::canonicalize(std::env::temp_dir()).map_err(|error| {
        io(
            "cannot inspect temporary directory",
            Path::new("temporary directory"),
            error,
        )
    })?;
    let temp = crate::canonical_identity(&temp);
    for (root, _) in &roots {
        if temp.starts_with(crate::canonical_identity(root)) {
            return Err("nuget temporary directory is inside a project root".into());
        }
    }
    let mut project_files = Vec::new();
    for (root, _) in &roots {
        project_files.push(collect_project_files(root)?);
    }
    let mut writes = Vec::new();
    for artifact in &plan.artifacts {
        if artifact.rebuild || !artifact.path.exists() {
            writes.push(artifact.path.clone());
        }
    }
    for package in &plan.packages {
        writes.push(plan.dist.join(crate::package_filename(plan, package)?));
        if package.format.starts_with("install.") {
            for id in &package.artifacts {
                let artifact = plan
                    .artifacts
                    .iter()
                    .find(|artifact| &artifact.id == id)
                    .ok_or("unknown package artifact")?;
                writes.push(
                    plan.dist.join(
                        artifact
                            .path
                            .file_name()
                            .ok_or("invalid artifact filename")?,
                    ),
                );
            }
        }
    }
    for algorithm in &plan.checksum.algorithms {
        writes.push(plan.dist.join(vaelpack_checksum::filename(algorithm)?));
    }
    for write in writes {
        let identity = crate::output_identity(&write, false)?;
        for (root, project) in &roots {
            if identity.starts_with(crate::canonical_identity(root)) {
                return Err("planned output is inside a NuGet project root".into());
            }
            if fs::metadata(&write).is_ok()
                && same_file::is_same_file(&write, project)
                    .map_err(|error| io("cannot compare nuget output", &write, error))?
            {
                return Err("planned output aliases a NuGet project file".into());
            }
        }
        match fs::symlink_metadata(&write) {
            Ok(metadata) => {
                if is_symlink_or_reparse(&metadata) {
                    return Err("planned output is a symlink or reparse point".into());
                }
                let aliases = if metadata.is_file() {
                    #[cfg(unix)]
                    {
                        project_files
                            .iter()
                            .any(|files| files.aliases(&write, &metadata))
                    }
                    #[cfg(not(unix))]
                    {
                        project_files.iter().try_fold(false, |found, files| {
                            if found {
                                Ok(true)
                            } else {
                                files.aliases(&write, &metadata)
                            }
                        })?
                    }
                } else {
                    false
                };
                if aliases {
                    return Err("planned output aliases a file in a NuGet project root".into());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io("cannot inspect planned output", &write, error)),
        }
        crate::validate_writable_file(&write)?;
    }
    Ok(())
}

fn directory_argument(path: &Path) -> Result<String, Error> {
    let mut value = path
        .to_str()
        .ok_or("invalid nuget scratch path")?
        .to_owned();
    if !value.ends_with(std::path::MAIN_SEPARATOR) {
        value.push(std::path::MAIN_SEPARATOR);
    }
    Ok(value)
}

fn safe_path(executable: &Path) -> Result<std::ffi::OsString, Error> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(directory) = executable.parent() {
        paths.push(directory.to_owned());
    }
    #[cfg(unix)]
    {
        paths.push(PathBuf::from("/usr/bin"));
        paths.push(PathBuf::from("/bin"));
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SYSTEMROOT") {
        paths.push(PathBuf::from(&root).join("system32"));
        paths.push(PathBuf::from(root));
    }
    std::env::join_paths(paths).map_err(|_| "invalid nuget PATH".into())
}

fn write_config(path: &Path) -> Result<(), Error> {
    fs::write(
        path,
        b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<configuration><packageSources><clear /></packageSources></configuration>\n",
    )
    .map_err(|error| io("cannot write nuget config", path, error))
}

fn scratch(directory: &Path) -> Result<tempfile::TempDir, Error> {
    let temp_root = fs::canonicalize(std::env::temp_dir()).map_err(|error| {
        io(
            "cannot inspect temporary directory",
            Path::new("temporary directory"),
            error,
        )
    })?;
    if crate::canonical_identity(&temp_root).starts_with(crate::canonical_identity(directory)) {
        return Err("nuget scratch directory is inside the project directory".into());
    }
    let scratch = tempfile::Builder::new()
        .prefix("vpack-nuget-")
        .tempdir()
        .map_err(|error| io("cannot create nuget scratch", Path::new("scratch"), error))?;
    for name in ["home", "tmp", "packages", "out", "bin", "obj", "nuspec"] {
        fs::create_dir(scratch.path().join(name))
            .map_err(|error| io("cannot create nuget scratch", Path::new("scratch"), error))?;
    }
    Ok(scratch)
}

fn pack_command(
    info: &ProjectInfo,
    metadata: &NugetMetadata,
    root: &Path,
) -> Result<Command, Error> {
    let config = root.join("NuGet.config");
    write_config(&config)?;
    let packages = info
        .packages
        .clone()
        .unwrap_or_else(|| root.join("packages"));
    let mut command = Command::new(&metadata.executable);
    command
        .arg("pack")
        .arg(&info.project)
        .args(["--no-restore", "--disable-build-servers", "--nologo"])
        .args(["-c", "Release", "-o"])
        .arg(root.join("out"))
        .arg("--configfile")
        .arg(&config)
        .arg("-p:NuGetAudit=false")
        .arg(format!(
            "-p:OutputPath={}",
            directory_argument(&root.join("bin"))?
        ))
        .arg(format!(
            "-p:IntermediateOutputPath={}",
            directory_argument(&root.join("obj"))?
        ))
        .arg(format!(
            "-p:NuspecOutputPath={}",
            directory_argument(&root.join("nuspec"))?
        ))
        .current_dir(&info.directory)
        .env_clear()
        .env("PATH", safe_path(&metadata.executable)?)
        .env("HOME", root.join("home"))
        .env("DOTNET_CLI_HOME", root.join("home"))
        .env("NUGET_PACKAGES", packages)
        .env("TMPDIR", root.join("tmp"))
        .env("TMP", root.join("tmp"))
        .env("TEMP", root.join("tmp"))
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .env("DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE", "1")
        .env("DOTNET_SDK_VULNERABILITY_CHECK_DISABLE", "1")
        .env("DOTNET_MULTILEVEL_LOOKUP", "0")
        .env("DOTNET_HOST_PATH", &metadata.executable)
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        if let Some(value) = std::env::var_os("SYSTEMROOT") {
            command.env("SYSTEMROOT", value);
        }
        if let Some(value) = std::env::var_os("COMSPEC") {
            command.env("COMSPEC", value);
        }
        command.env("USERPROFILE", root.join("home"));
    }
    if std::env::var_os("VPACK_DOTNET_DIAGNOSTICS").is_some_and(|value| value == "1") {
        command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    Ok(command)
}

fn produced(out: &Path, expected: &str) -> Result<PathBuf, Error> {
    let mut packages = Vec::new();
    for entry in fs::read_dir(out)
        .map_err(|error| io("cannot inspect nuget output", Path::new("out"), error))?
    {
        let entry =
            entry.map_err(|error| io("cannot inspect nuget output", Path::new("out"), error))?;
        let path = entry.path();
        if path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("nupkg"))
            && entry
                .file_type()
                .map_err(|error| io("cannot inspect nuget output", Path::new("out"), error))?
                .is_file()
        {
            packages.push(path);
        }
    }
    match packages.as_slice() {
        [path] if path.file_name().and_then(OsStr::to_str) == Some(expected) => Ok(path.clone()),
        [_] => Err(
            "dotnet pack produced an unexpected package; PackageId and Version must match".into(),
        ),
        [] => Err("dotnet pack produced no package".into()),
        _ => Err("dotnet pack produced multiple packages".into()),
    }
}

fn package_identity(source: &str) -> Result<(String, String, bool), Error> {
    let mut reader = Reader::from_str(source);
    let mut current: Option<&str> = None;
    let mut id = String::new();
    let mut version = String::new();
    let mut tool = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                let local = local_name(element.name().as_ref()).to_vec();
                if local == b"id" {
                    current = Some("id");
                } else if local == b"version" {
                    current = Some("version");
                } else if local == b"packageType"
                    && attribute_value(&element, b"name")?
                        .is_some_and(|value| value.eq_ignore_ascii_case("DotnetTool"))
                {
                    tool = true;
                }
            }
            Ok(Event::Empty(element)) => {
                if local_name(element.name().as_ref()) == b"packageType"
                    && attribute_value(&element, b"name")?
                        .is_some_and(|value| value.eq_ignore_ascii_case("DotnetTool"))
                {
                    tool = true;
                }
            }
            Ok(Event::Text(text)) => {
                if let Some(field) = current {
                    let content = text.xml10_content();
                    match field {
                        "id" => id.push_str(&content),
                        "version" => version.push_str(&content),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(element)) => {
                let local = local_name(element.name().as_ref()).to_vec();
                if (current == Some("id") && local.as_slice() == b"id")
                    || (current == Some("version") && local.as_slice() == b"version")
                {
                    current = None;
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err("invalid nuget package metadata".into()),
        }
    }
    let id = id.trim();
    let version = version.trim();
    if id.is_empty() || version.is_empty() {
        return Err("nuget package metadata is incomplete".into());
    }
    Ok((id.to_owned(), version.to_owned(), tool))
}

#[derive(Debug)]
struct ToolCommand {
    name: String,
    entry: String,
    runner: String,
}

fn tool_command(source: &str) -> Result<ToolCommand, Error> {
    let mut reader = Reader::from_str(source);
    let mut commands = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                if !local_name(element.name().as_ref()).eq_ignore_ascii_case(b"Command") {
                    continue;
                }
                let name = attribute_value(&element, b"Name")?
                    .ok_or("nuget package command has no name")?;
                let entry = attribute_value(&element, b"EntryPoint")?
                    .ok_or("nuget package command has no entry point")?;
                let runner = attribute_value(&element, b"Runner")?
                    .ok_or("nuget package command has no runner")?;
                commands.push(ToolCommand {
                    name,
                    entry,
                    runner,
                });
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => return Err("invalid nuget package tool settings".into()),
        }
    }
    match commands.as_slice() {
        [command] => Ok(ToolCommand {
            name: command.name.clone(),
            entry: command.entry.clone(),
            runner: command.runner.clone(),
        }),
        [] => Err("nuget package has no tool command".into()),
        _ => Err("nuget package has multiple tool commands".into()),
    }
}

fn le_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn le_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn has_eocd_signature(bytes: &[u8]) -> bool {
    let signature = EOCD_SIGNATURE.to_le_bytes();
    bytes
        .windows(signature.len())
        .any(|window| window == signature)
}

fn validate_local_header(
    file: &mut fs::File,
    local_offset: u64,
    compressed_size: u64,
    central_offset: u64,
) -> Result<(), Error> {
    if local_offset >= central_offset {
        return Err("nuget package central directory local header offset is invalid".into());
    }
    let local_end = local_offset
        .checked_add(LOCAL_HEADER_BYTES as u64)
        .ok_or("invalid nuget package local header")?;
    if local_end > central_offset {
        return Err("nuget package local header overlaps the central directory".into());
    }
    let mut local = [0u8; LOCAL_HEADER_BYTES];
    file.seek(SeekFrom::Start(local_offset))
        .and_then(|_| file.read_exact(&mut local))
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
    if le_u32(&local, 0) != LOCAL_FILE_HEADER_SIGNATURE {
        return Err("nuget package local file header is invalid".into());
    }
    if le_u32(&local, 18) == u32::MAX || le_u32(&local, 22) == u32::MAX {
        return Err("nuget package local file header uses unsupported ZIP64 fields".into());
    }
    let local_name = usize::from(le_u16(&local, 26));
    let local_extra = usize::from(le_u16(&local, 28));
    if local_name > MAX_PACKAGE_ENTRY_NAME_BYTES || local_extra > MAX_CENTRAL_EXTRA_BYTES {
        return Err("nuget package local file header fields are too large".into());
    }
    if local_extra != 0 {
        return Err("nuget package local extra fields are unsupported".into());
    }
    let data_start = local_end
        .checked_add(local_name as u64)
        .and_then(|value| value.checked_add(local_extra as u64))
        .ok_or("invalid nuget package local header")?;
    let data_end = data_start
        .checked_add(compressed_size)
        .ok_or("invalid nuget package local file data")?;
    if data_end > central_offset {
        return Err("nuget package local file data overlaps the central directory".into());
    }
    Ok(())
}

// Walks every declared central-directory header and verifies that the exact
// header sequence fills the declared range. Variable fields are bounded, and
// local header offsets must point before the central directory with their
// fixed and variable fields inside the local data region.
fn validate_central_directory(
    file: &mut fs::File,
    central_offset: u64,
    entries: usize,
    eocd_offset: u64,
) -> Result<(), Error> {
    let mut cursor = central_offset;
    let mut variable = Vec::new();
    for _ in 0..entries {
        let header_end = cursor
            .checked_add(CENTRAL_HEADER_BYTES as u64)
            .ok_or("invalid nuget package central directory")?;
        if header_end > eocd_offset {
            return Err("nuget package central directory is truncated".into());
        }
        let mut fixed = [0u8; CENTRAL_HEADER_BYTES];
        file.seek(SeekFrom::Start(cursor))
            .and_then(|_| file.read_exact(&mut fixed))
            .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
        if le_u32(&fixed, 0) != CENTRAL_DIRECTORY_SIGNATURE {
            return Err("nuget package central directory header is invalid".into());
        }
        if has_eocd_signature(&fixed) {
            return Err("nuget package central directory contains an end-record signature".into());
        }
        let name_len = usize::from(le_u16(&fixed, 28));
        let extra_len = usize::from(le_u16(&fixed, 30));
        let comment_len = usize::from(le_u16(&fixed, 32));
        if name_len > MAX_PACKAGE_ENTRY_NAME_BYTES {
            return Err("nuget package central directory entry name is too large".into());
        }
        if extra_len != 0 {
            return Err("nuget package central extra fields are unsupported".into());
        }
        if comment_len > MAX_CENTRAL_COMMENT_BYTES {
            return Err("nuget package central directory entry comment is too large".into());
        }
        if le_u16(&fixed, 34) != 0 {
            return Err("nuget package central directory uses multiple disks".into());
        }
        if le_u32(&fixed, 20) == u32::MAX
            || le_u32(&fixed, 24) == u32::MAX
            || le_u32(&fixed, 42) == u32::MAX
        {
            return Err("nuget package central directory uses unsupported ZIP64 fields".into());
        }
        let compressed_size = u64::from(le_u32(&fixed, 20));
        let local_offset = u64::from(le_u32(&fixed, 42));
        let variable_len = name_len
            .checked_add(extra_len)
            .and_then(|value| value.checked_add(comment_len))
            .ok_or("invalid nuget package central directory")?;
        let next = header_end
            .checked_add(variable_len as u64)
            .ok_or("invalid nuget package central directory")?;
        if next > eocd_offset {
            return Err(
                "nuget package central directory entry fields exceed the declared size".into(),
            );
        }
        variable.clear();
        variable.resize(variable_len, 0);
        file.seek(SeekFrom::Start(header_end))
            .and_then(|_| file.read_exact(&mut variable))
            .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
        if has_eocd_signature(&variable) {
            return Err("nuget package central directory contains an end-record signature".into());
        }
        validate_local_header(file, local_offset, compressed_size, central_offset)?;
        cursor = next;
    }
    if cursor != eocd_offset {
        return Err("nuget package central directory size does not match its entries".into());
    }
    Ok(())
}

// Validates the end record and central-directory layout before the zip reader
// is constructed. Only single-disk ZIP32 archives with a local header at byte
// zero and an end record at the exact end of the file are accepted. The
// declared central-directory bytes and entry count are bounded here so the
// constructor cannot allocate from an unchecked central directory.
#[derive(Debug)]
struct ArchiveLayout {
    entries: usize,
    floor: u64,
}

fn archive_preflight(file: &mut fs::File, file_len: u64) -> Result<ArchiveLayout, Error> {
    if file_len > MAX_PACKAGE_BYTES {
        return Err("nuget package is too large".into());
    }
    if file_len < EOCD_MIN_BYTES as u64 {
        return Err("nuget package is not a valid archive".into());
    }
    let mut first = [0u8; 4];
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.read_exact(&mut first))
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
    if le_u32(&first, 0) != 0x0403_4b50 {
        return Err("nuget package does not start with a local file header".into());
    }

    let tail_len = usize::try_from(file_len.min((EOCD_MIN_BYTES + EOCD_MAX_COMMENT_BYTES) as u64))
        .map_err(|_| Error::Invalid("nuget package is too large".into()))?;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(file_len - tail_len as u64))
        .and_then(|_| file.read_exact(&mut tail))
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;

    let mut eocd = None;
    for position in 0..=tail_len - EOCD_MIN_BYTES {
        if le_u32(&tail, position) != EOCD_SIGNATURE {
            continue;
        }
        eocd = Some(position);
    }
    let position = eocd.ok_or("nuget package is not a valid archive")?;
    let comment = le_u16(&tail, position + 20) as usize;
    if position + EOCD_MIN_BYTES + comment != tail_len {
        return Err("nuget package end record does not end at the file end".into());
    }
    let eocd_offset = file_len - tail_len as u64 + position as u64;

    let disk = le_u16(&tail, position + 4);
    let central_disk = le_u16(&tail, position + 6);
    let entries_on_disk = le_u16(&tail, position + 8);
    let entries = le_u16(&tail, position + 10);
    let central_size = u64::from(le_u32(&tail, position + 12));
    let central_offset = u64::from(le_u32(&tail, position + 16));
    // Match zip 2.6.1's overlapping backwards-search windows, including
    // long comments: permit the complete window containing the chosen EOCD.
    let mut window = file_len.saturating_sub(ZIP_READER_WINDOW_BYTES);
    while window > eocd_offset {
        window = window.saturating_sub(ZIP_READER_WINDOW_STEP);
    }
    let floor = central_offset.min(window);

    let mut locator = [0u8; ZIP64_LOCATOR_BYTES];
    let locator_bytes = ZIP64_LOCATOR_BYTES as u64;
    let has_locator = if eocd_offset >= locator_bytes {
        file.seek(SeekFrom::Start(eocd_offset - locator_bytes))
            .and_then(|_| file.read_exact(&mut locator))
            .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
        le_u32(&locator, 0) == ZIP64_LOCATOR_SIGNATURE
    } else {
        false
    };
    if has_locator
        || entries == u16::MAX
        || entries_on_disk == u16::MAX
        || central_size == u64::from(u32::MAX)
        || central_offset == u64::from(u32::MAX)
    {
        return Err("nuget package uses an unsupported ZIP64 archive".into());
    }
    if disk != 0 || central_disk != 0 {
        return Err("nuget package uses a multi-disk archive".into());
    }
    if entries_on_disk != entries {
        return Err("nuget package has inconsistent entry counts".into());
    }
    if entries == 0 || central_size == 0 {
        return Err("nuget package has no entries".into());
    }
    if central_size > MAX_CENTRAL_DIRECTORY_BYTES {
        return Err("nuget package central directory is too large".into());
    }
    let entries = usize::from(entries);
    if entries > MAX_PACKAGE_ENTRIES {
        return Err("nuget package has too many entries".into());
    }
    let central_end = central_offset
        .checked_add(central_size)
        .ok_or("invalid nuget package central directory")?;
    if central_end != eocd_offset {
        return Err("nuget package central directory is not adjacent to the end record".into());
    }
    validate_central_directory(file, central_offset, entries, eocd_offset)?;
    // Every signature visible to the constructor must be the chosen EOCD.
    // Scan across header/field boundaries too, not each field in isolation.
    let mut visible = vec![
        0;
        usize::try_from(file_len - floor)
            .map_err(|_| Error::Invalid("nuget package is too large".into()))?
    ];
    file.seek(SeekFrom::Start(floor))
        .and_then(|_| file.read_exact(&mut visible))
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
    for (index, bytes) in visible.windows(4).enumerate() {
        if bytes == EOCD_SIGNATURE.to_le_bytes() && floor + index as u64 != eocd_offset {
            return Err("nuget package has ambiguous end-of-central-directory records".into());
        }
    }

    Ok(ArchiveLayout { entries, floor })
}

// Exposes the archive to the zip reader but blocks reads before the validated
// reader window until construction succeeds. This prevents the reader's own
// EOCD fallback from seeking into local file data and treating an earlier
// unchecked record as authoritative. Offsets are unchanged.
struct BoundedSeekFile {
    file: fs::File,
    position: u64,
    length: u64,
    floor: u64,
    unrestricted: Rc<Cell<bool>>,
}

impl BoundedSeekFile {
    fn new(
        mut file: fs::File,
        length: u64,
        floor: u64,
        unrestricted: Rc<Cell<bool>>,
    ) -> std::io::Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        Ok(Self {
            file,
            position: 0,
            length,
            floor,
            unrestricted,
        })
    }

    fn ensure(&self, position: u64) -> std::io::Result<()> {
        if self.unrestricted.get() || position >= self.floor {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "nuget package earlier end record is unsupported",
            ))
        }
    }

    fn target(&self, position: SeekFrom) -> std::io::Result<u64> {
        let (base, offset) = match position {
            SeekFrom::Start(offset) => (0i128, i128::from(offset)),
            SeekFrom::End(offset) => (i128::from(self.length), i128::from(offset)),
            SeekFrom::Current(offset) => (i128::from(self.position), i128::from(offset)),
        };
        let target = base.checked_add(offset).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid nuget package seek",
            )
        })?;
        u64::try_from(target).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid nuget package seek",
            )
        })
    }
}

impl std::io::Read for BoundedSeekFile {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.ensure(self.position)?;
        let read = self.file.read(buffer)?;
        self.position = self
            .position
            .saturating_add(u64::try_from(read).unwrap_or(0));
        Ok(read)
    }
}

impl std::io::Seek for BoundedSeekFile {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = self.target(position)?;
        self.ensure(target)?;
        let actual = self.file.seek(SeekFrom::Start(target))?;
        self.position = actual;
        Ok(actual)
    }
}

fn package_entries<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<BTreeSet<String>, Error> {
    if archive.len() > MAX_PACKAGE_ENTRIES {
        return Err("nuget package has too many entries".into());
    }
    let mut names = BTreeSet::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| Error::Invalid("nuget package is not a valid archive".into()))?;
        let name = entry
            .name()
            .map_err(|_| Error::Invalid("nuget package contains an invalid entry name".into()))?
            .into_owned();
        if name.len() > MAX_PACKAGE_ENTRY_NAME_BYTES {
            return Err("nuget package contains an overlong entry name".into());
        }
        if name.contains("..") || name.starts_with('/') || name.starts_with('\\') {
            return Err("nuget package contains an unsafe path".into());
        }
        if !names.insert(name) {
            return Err("nuget package contains duplicate entries".into());
        }
    }
    Ok(names)
}

// Opens and constructs the zip reader only after the independent preflight
// validates the exact central-directory sequence and bounds. The reader blocks
// its own EOCD fallback before construction succeeds.
fn open_package(path: &Path) -> Result<(ZipArchive<BoundedSeekFile>, usize), Error> {
    let mut file = fs::File::open(path)
        .map_err(|error| io("cannot open nuget package", Path::new("package"), error))?;
    let file_len = file
        .metadata()
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?
        .len();
    let layout = archive_preflight(&mut file, file_len)?;
    let unrestricted = Rc::new(Cell::new(false));
    let reader = BoundedSeekFile::new(file, file_len, layout.floor, Rc::clone(&unrestricted))
        .map_err(|error| io("cannot inspect nuget package", Path::new("package"), error))?;
    let archive = ZipArchive::new(reader)
        .map_err(|_| Error::Invalid("nuget package is not a valid archive".into()))?;
    unrestricted.set(true);
    if archive.len() != layout.entries {
        return Err("nuget package central directory entry count is inconsistent".into());
    }
    Ok((archive, layout.entries))
}

/// Inspects the produced package within fixed limits.
///
/// The archive must be single-disk ZIP32 with a local file header at byte zero
/// and one unambiguous end record ending at the exact file end. ZIP64 and
/// multi-disk forms are rejected. At most 256 MiB of archive, 32 MiB of
/// central directory, 4096 entries, 4096 bytes per entry name, 4096 bytes per
/// entry comment. All central and local extra fields are rejected, including
/// malformed fields and ZIP64 overrides. These restrictions are
/// enforced before opening the ZIP reader. Every central-directory header is parsed in sequence: variable
/// fields must fit the declared range, local offsets must point before the
/// central directory, and the sequence must end exactly at the end record. An
/// additional end-record signature at or after the bounded reader's allowed
/// window start, including inside central-directory fields, is rejected as
/// ambiguous. Earlier local data is not scanned because the reader blocks
/// reads before that window until construction succeeds. The nuspec is at most
/// 1 MiB, and tool settings and runtime configuration are at most 64 KiB each.
/// Only those entries are read, through bounded readers. Duplicate names,
/// unsafe paths, unexpected tool layouts, and malformed or incompatible
/// runtime configuration are rejected. This checks package structure and
/// metadata only; it does not execute the tool, load managed assemblies, or
/// claim that the entry point is otherwise valid.
fn inspect_package(
    path: &Path,
    package_id: &str,
    version: &str,
    info: &ProjectInfo,
) -> Result<(), Error> {
    let (mut archive, _) = open_package(path)?;
    let names = package_entries(&mut archive)?;
    let nuspec_name = format!("{package_id}.nuspec");
    if !names.contains(&nuspec_name) {
        return Err("nuget package metadata does not match package_id".into());
    }
    let nuspec = read_archive_text(&mut archive, &nuspec_name, MAX_NUSPEC_BYTES, "metadata")?;
    let (id, nuspec_version, tool) = package_identity(&nuspec)?;
    if id != package_id || nuspec_version != version {
        return Err("nuget package identity does not match the configured package".into());
    }
    if !tool {
        return Err("nuget package is not a .NET tool".into());
    }
    let tool_dirs: BTreeSet<(String, String)> = names
        .iter()
        .filter_map(|name| {
            let mut parts = name.split('/');
            if parts.next()? != "tools" {
                return None;
            }
            Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
        })
        .collect();
    let expected_tool_dir = (info.framework.clone(), "any".to_owned());
    if tool_dirs != BTreeSet::from([expected_tool_dir]) {
        return Err(
            "nuget package tool layout is not a single framework-dependent any package".into(),
        );
    }
    let settings_name = format!("tools/{}/any/DotnetToolSettings.xml", info.framework);
    if names
        .iter()
        .filter(|name| name.ends_with("DotnetToolSettings.xml"))
        .count()
        != 1
    {
        return Err("nuget package tool settings are missing or duplicated".into());
    }
    let settings = read_archive_text(
        &mut archive,
        &settings_name,
        MAX_TOOL_SETTINGS_BYTES,
        "tool settings",
    )?;
    let command = tool_command(&settings)?;
    if command.name != info.command {
        return Err("nuget package command does not match ToolCommandName".into());
    }
    if !command.runner.eq_ignore_ascii_case("dotnet") {
        return Err("nuget package command runner is not dotnet".into());
    }
    if !valid_component(command.entry.strip_suffix(".dll").unwrap_or("")) {
        return Err("nuget package entry point is unsafe".into());
    }
    if command.entry != format!("{}.dll", info.assembly) {
        return Err("nuget package entry point does not match AssemblyName".into());
    }
    let tool_dir = format!("tools/{}/any/", info.framework);
    if !names.contains(&format!("{tool_dir}{}", command.entry)) {
        return Err("nuget package entry point is missing".into());
    }
    let runtime = command
        .entry
        .strip_suffix(".dll")
        .ok_or("nuget package entry point is not a dll")?;
    let runtime_name = format!("{tool_dir}{runtime}.runtimeconfig.json");
    let runtime_configs: Vec<_> = names
        .iter()
        .filter(|name| name.ends_with(".runtimeconfig.json"))
        .collect();
    match runtime_configs.as_slice() {
        [] => return Err("nuget package runtime configuration is missing".into()),
        [name] if **name == runtime_name => {}
        [_] => {
            return Err(
                "nuget package runtime configuration does not match the entry point".into(),
            );
        }
        _ => return Err("nuget package runtime configuration is duplicated".into()),
    }
    let runtime_config = read_archive_entry(
        &mut archive,
        &runtime_name,
        MAX_RUNTIMECONFIG_BYTES,
        "runtime configuration",
    )?;
    validate_runtime_config(&runtime_config, &info.framework)?;
    Ok(())
}

/// Builds a local .NET tool package from a trusted, already restored project.
pub(crate) fn write(destination: &Path, plan: &Plan, package: &Package) -> Result<(), Error> {
    let info = validate(plan, package)?;
    let metadata = package.nuget.as_ref().ok_or("nuget requires metadata")?;
    let expected = format!("{}.{}.nupkg", metadata.package_id, plan.project.version);
    let scratch = scratch(&info.directory)?;
    let status = pack_command(&info, metadata, scratch.path())?
        .status()
        .map_err(|error| io("cannot execute dotnet pack", Path::new("dotnet"), error))?;
    if !status.success() {
        return Err("dotnet pack failed".into());
    }
    let package = produced(&scratch.path().join("out"), &expected)?;
    inspect_package(&package, &metadata.package_id, &plan.project.version, &info)?;
    copy(&package, destination)
}

fn copy(source: &Path, destination: &Path) -> Result<(), Error> {
    let parent = destination.parent().ok_or("invalid nuget output")?;
    let mut input = fs::File::open(source)
        .map_err(|error| io("cannot open nuget package", Path::new("package"), error))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| io("cannot create nuget output", destination, error))?;
    std::io::copy(&mut input, temporary.as_file_mut())
        .map_err(|error| io("cannot write nuget output", destination, error))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| io("cannot write nuget output", destination, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|error| io("cannot set nuget output permissions", destination, error))?;
    }
    temporary.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            Error::Invalid("nuget output already exists".into())
        } else {
            io("cannot create nuget output", destination, error.error)
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case-insensitive macOS APFS folds ß to ss, preventing these siblings from coexisting.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn validate_assets_rejects_distinct_unicode_restore_cache_directories() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let assets = project.join("obj/project.assets.json");
        fs::create_dir_all(assets.parent().unwrap()).unwrap();
        let packages = temp.path().join("straße");
        let distinct_packages = temp.path().join("strasse");
        fs::create_dir(&packages).unwrap();
        fs::create_dir(&distinct_packages).unwrap();
        fs::write(
            &assets,
            serde_json::json!({
                "packageFolders": {distinct_packages.to_string_lossy().into_owned(): {}}
            })
            .to_string(),
        )
        .unwrap();
        let metadata = NugetMetadata {
            project: project.join("App.csproj"),
            executable: temp.path().join("dotnet"),
            package_id: "App".into(),
            packages: Some(packages),
        };
        let error = super::validate_assets(&project, &metadata).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("nuget packages do not match the project restore assets"),
            "{error}"
        );
    }

    #[test]
    fn validate_assets_rejects_mismatched_restore_cache_directory() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let assets = project.join("obj/project.assets.json");
        fs::create_dir_all(assets.parent().unwrap()).unwrap();
        let packages = temp.path().join("cache-a");
        let distinct_packages = temp.path().join("cache-b");
        fs::create_dir(&packages).unwrap();
        fs::create_dir(&distinct_packages).unwrap();
        fs::write(
            &assets,
            serde_json::json!({
                "packageFolders": {distinct_packages.to_string_lossy().into_owned(): {}}
            })
            .to_string(),
        )
        .unwrap();
        let metadata = NugetMetadata {
            project: project.join("App.csproj"),
            executable: temp.path().join("dotnet"),
            package_id: "App".into(),
            packages: Some(packages),
        };
        let error = super::validate_assets(&project, &metadata).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("nuget packages do not match the project restore assets"),
            "{error}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn nuget_validate_assets_and_writes_handle_windows_case_variations() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("NugetProj");
        fs::create_dir_all(project.join("obj")).unwrap();
        let project_file = project.join("App.csproj");
        fs::write(
            &project_file,
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net8.0</TargetFramework><PackAsTool>true</PackAsTool><PackageId>App</PackageId><ToolCommandName>app</ToolCommandName><Version>1.0.0</Version></PropertyGroup></Project>",
        )
        .unwrap();
        let packages = temp.path().join("PkgCache");
        fs::create_dir(&packages).unwrap();
        let executable = temp.path().join("dotnet.exe");
        fs::write(&executable, b"").unwrap();
        fs::write(
            project.join("obj/project.assets.json"),
            serde_json::json!({
                "packageFolders": {
                    temp.path().join("PKGCACHE").to_string_lossy().into_owned(): {}
                }
            })
            .to_string(),
        )
        .unwrap();
        let metadata = NugetMetadata {
            project: project_file.clone(),
            executable,
            package_id: "App".into(),
            packages: Some(packages),
        };
        assert!(
            super::validate_assets(&fs::canonicalize(&project).unwrap(), &metadata)
                .unwrap()
                .is_some()
        );
        let packages_inside_project = temp.path().join("nugetproj/pkg");
        fs::create_dir(&packages_inside_project).unwrap();
        let inside_metadata = NugetMetadata {
            packages: Some(packages_inside_project),
            ..metadata.clone()
        };
        let error = super::validate_assets(&fs::canonicalize(&project).unwrap(), &inside_metadata)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("nuget packages must be outside the project directory"),
            "{error}"
        );
        let plan: Plan = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "project": {"name": "test", "version": "1.0.0"},
            "dist": temp.path().join("dist"),
            "artifact": [{
                "id": "app",
                "path": temp.path().join("nugetproj/out.bin"),
                "build": {"tool": "command", "argv": "cmd /C copy source {out}"}
            }],
            "package": [{
                "format": "nuget",
                "artifacts": [],
                "nuget": metadata
            }]
        }))
        .unwrap();
        let error = super::validate_writes(&plan).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("planned output is inside a NuGet project root"),
            "{error}"
        );
        let error = crate::validate_outputs(&plan, true).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("planned output is inside a NuGet project root"),
            "{error}"
        );
    }

    #[test]
    fn duplicate_properties_are_rejected_case_insensitively() {
        let source = r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><PackAsTool>true</PackAsTool></PropertyGroup><PropertyGroup><PACKASTOOL>false</PACKASTOOL></PropertyGroup></Project>"#;
        let error = declarations(source).unwrap_err().to_string();
        assert!(error.contains("more than once"), "{error}");
    }

    #[test]
    fn framework_versions_must_be_three_numeric_components() {
        assert_eq!(framework_version("11.0.0"), Some((11, 0)));
        for value in [
            "11.0",
            "11.0.0-",
            "11.0.0+garbage",
            "11.0.0-preview.1",
            "11.0.0.0",
            "011.0.0",
        ] {
            assert_eq!(framework_version(value), None, "{value}");
        }
    }

    #[test]
    fn archive_preflight_rejects_a_huge_declared_central_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crafted.nupkg");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&(32 * 1024 * 1024 + 1u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        let length = file.metadata().unwrap().len();
        let error = archive_preflight(&mut file, length)
            .unwrap_err()
            .to_string();
        assert!(error.contains("central directory is too large"), "{error}");
    }

    #[test]
    fn archive_preflight_rejects_central_variable_fields_beyond_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crafted.nupkg");
        let central_offset = 64usize;
        let mut bytes = vec![0u8; central_offset];
        bytes[..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        let mut header = [0u8; CENTRAL_HEADER_BYTES];
        header[..4].copy_from_slice(&CENTRAL_DIRECTORY_SIGNATURE.to_le_bytes());
        header[28..30].copy_from_slice(&4096u16.to_le_bytes());
        header[30..32].copy_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&header);
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&46u32.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(central_offset).unwrap().to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        fs::write(&path, bytes).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        let length = file.metadata().unwrap().len();
        let error = archive_preflight(&mut file, length)
            .unwrap_err()
            .to_string();
        assert!(error.contains("exceed the declared size"), "{error}");
    }

    fn sample_zip() -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer
            .start_file("a", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"payload").unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn file_for(bytes: &[u8]) -> (tempfile::TempDir, fs::File) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.nupkg");
        fs::write(&path, bytes).unwrap();
        let file = fs::File::open(path).unwrap();
        (dir, file)
    }

    #[test]
    fn constructor_fallback_cannot_escape_preflight() {
        let mut bytes = sample_zip();
        let old_eocd = bytes.len() - EOCD_MIN_BYTES;
        let old_central = le_u32(&bytes, old_eocd + 16) as usize;
        let central = bytes[old_central..old_eocd].to_vec();
        bytes.extend_from_slice(&vec![0; 6000]);
        let new_central = bytes.len();
        // Corrupt the trailing central directory and leave a gap before EOCD so
        // zip 9's constructor rejects the trailing EOCD and falls back to old_eocd.
        bytes.extend_from_slice(&vec![0; central.len() + 1]);
        let mut eocd = bytes[old_eocd..old_eocd + EOCD_MIN_BYTES].to_vec();
        eocd[16..20].copy_from_slice(&u32::try_from(new_central).unwrap().to_le_bytes());
        bytes.extend_from_slice(&eocd);
        let (_dir, file) = file_for(&bytes);
        // Establish that the ordinary constructor actually falls back to old_eocd.
        assert!(ZipArchive::new(std::io::Cursor::new(bytes.clone())).is_ok());
        let restricted = Rc::new(Cell::new(false));
        let reader = BoundedSeekFile::new(
            file,
            bytes.len() as u64,
            u64::try_from(new_central).unwrap(),
            restricted,
        )
        .unwrap();
        assert!(ZipArchive::new(reader).is_err());
    }

    #[test]
    fn long_comment_is_accepted() {
        let mut bytes = sample_zip();
        let end = bytes.len();
        bytes[end - 2..end].copy_from_slice(&6000u16.to_le_bytes());
        bytes.extend_from_slice(&vec![b'x'; 6000]);
        let (_dir, mut file) = file_for(&bytes);
        let layout = archive_preflight(&mut file, bytes.len() as u64).unwrap();
        let reader = BoundedSeekFile::new(
            file,
            bytes.len() as u64,
            layout.floor,
            Rc::new(Cell::new(false)),
        )
        .unwrap();
        assert!(ZipArchive::new(reader).is_ok());
    }

    #[test]
    fn zip64_extra_override_is_rejected() {
        let mut bytes = sample_zip();
        let eocd = bytes.len() - EOCD_MIN_BYTES;
        let central = le_u32(&bytes, eocd + 16) as usize;
        let name = le_u16(&bytes, central + 28) as usize;
        let mut extra = vec![1, 0, 24, 0];
        extra.extend_from_slice(&[0xff; 24]);
        bytes.splice(
            central + CENTRAL_HEADER_BYTES + name..central + CENTRAL_HEADER_BYTES + name,
            extra,
        );
        bytes[central + 30..central + 32].copy_from_slice(&28u16.to_le_bytes());
        let eocd = eocd + 28;
        let size = le_u32(&bytes, eocd + 12) + 28;
        bytes[eocd + 12..eocd + 16].copy_from_slice(&size.to_le_bytes());
        let (_dir, mut file) = file_for(&bytes);
        let err = archive_preflight(&mut file, bytes.len() as u64)
            .unwrap_err()
            .to_string();
        assert!(err.contains("extra fields are unsupported"), "{err}");
    }

    #[test]
    fn malformed_local_and_central_extras_are_rejected() {
        let original = sample_zip();
        for local in [true, false] {
            let mut bytes = original.clone();
            let eocd = bytes.len() - EOCD_MIN_BYTES;
            let central = le_u32(&bytes, eocd + 16) as usize;
            if local {
                bytes[28..30].copy_from_slice(&1u16.to_le_bytes());
            } else {
                bytes[central + 30..central + 32].copy_from_slice(&1u16.to_le_bytes());
            }
            let (_dir, mut file) = file_for(&bytes);
            let error = archive_preflight(&mut file, bytes.len() as u64)
                .unwrap_err()
                .to_string();
            assert!(error.contains("extra fields are unsupported"), "{error}");
        }
    }

    #[test]
    fn bounded_seek_file_blocks_early_reads_until_construction_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bytes");
        fs::write(&path, b"0123456789abcdef").unwrap();
        let file = fs::File::open(&path).unwrap();
        let unrestricted = Rc::new(Cell::new(false));
        let mut reader = BoundedSeekFile::new(file, 16, 10, Rc::clone(&unrestricted)).unwrap();
        let mut byte = [0u8; 1];
        assert!(reader.read(&mut byte).is_err());
        assert!(reader.seek(SeekFrom::Start(9)).is_err());
        reader.seek(SeekFrom::Start(10)).unwrap();
        let mut tail = [0u8; 6];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"abcdef");
        unrestricted.set(true);
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"012345");
    }
}
