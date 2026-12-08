// Type definitions for Vaelpack (`vpack.ts` / `vpack.js`) release configurations.
// Generated / maintained by vaelpack (`vpack schema --dts`).

export type Os = "linux" | "macos" | "windows" | "freebsd" | string;
/**
 * Normalized Vaelpack architecture identifiers (`amd64`, `arm64`, `x86`, `arm`, `riscv64`,
 * `ppc64le`, `s390x`, `loong64`). Ecosystem aliases such as `x86_64`, `x64`, `aarch64`, `386`,
 * `i686`, `armv7` are automatically normalized.
 */
export type Arch =
  | "amd64"
  | "arm64"
  | "x86"
  | "arm"
  | "riscv64"
  | "ppc64le"
  | "s390x"
  | "loong64"
  | "x86_64"
  | "aarch64"
  | "x64"
  | "386"
  | "i686"
  | string;

/** Ecosystem naming preset for emitted `{arch}` / `.Arch` labels. Defaults to `"vael"`. */
export type ArchPreset =
  | "vael"
  | "go"
  | "rust"
  | "dotnet"
  | "node"
  | "debian"
  | "rpm"
  | "pacman"
  | "winget"
  | "scoop";

export interface GitContext {
  tag: string;
  previousTag: string;
  commit: string;
  shortCommit: string;
  branch: string;
  dirty: boolean;
}

export interface ConfigContext {
  /** Current working directory where `vpack` was invoked. */
  cwd: string;
  hostOs: string;
  hostArch: string;
  isWindows: boolean;
  isLinux: boolean;
  isMacos: boolean;
  projectDir: string;
  configPath: string;
  env: Record<string, string>;
  /** Variables loaded from `.env` and `--env-file` sources via `neotales-dotenv`. */
  dotenv: Record<string, string>;
  /** CLI `--target` filters if provided. */
  targets: string[];
  snapshot: boolean;
  nightly: boolean;
  git: GitContext;
  /** Resolve a path relative to `projectDir`. */
  resolve(...parts: string[]): string;
  /** Check if a file or directory exists. */
  exists(path: string): boolean;
  /** Read a UTF-8 text file (e.g. `VERSION`, `Cargo.toml`). */
  readText(path: string): string;
  /** Read raw file bytes. */
  readBytes(path: string): Uint8Array;
  /** Read and JSON-parse a file (e.g. `package.json`, `deno.json`). */
  readJson<T = unknown>(path: string): T;
  /** Write UTF-8 text to a file. */
  writeText(path: string, content: string): void;
  /** Write raw bytes to a file. */
  writeBytes(path: string, bytes: Uint8Array): void;
  /** Execute an external command synchronously (no shell evaluation). */
  exec(program: string, args?: string[], opts?: Record<string, unknown>): unknown;
  /** Locate an executable on `PATH`. */
  which(program: string): string | null;
  /** Lookup an environment variable from `env`, `dotenv`, or fallback. */
  envGet(key: string, fallback?: string): string;
}

export interface BuildHookContext extends ConfigContext {
  artifact: ArtifactConfig;
  /** Temporary output path that the custom build function must write. */
  output: string;
  target?: TargetConfig;
  project: ProjectConfig;
  dist: string;
}

export interface PackageHookContext extends ConfigContext {
  package: PackageConfig;
  /** Resolved artifact file paths belonging to this package. */
  artifacts: string[];
  /** Destination path inside `dist` that the custom packager should write. */
  dest: string;
  dist: string;
  project: ProjectConfig;
  target?: TargetConfig;
}

export interface ProjectConfig {
  name: string;
  version: string;
  description?: string;
  homepage?: string;
  license?: string;
  maintainer?: string;
  dist?: string;
}

export interface TargetConfig {
  os: Os;
  arch: Arch;
  abi?: string;
}

export type BuilderTool =
  | "rust"
  | "cargo"
  | "go"
  | "odin"
  | "zig"
  | "dotnet"
  | "deno"
  | "bun"
  | "node"
  | "uv"
  | "ruby"
  | "command"
  | "script"
  | "cc";

export interface UvBuilderConfig {
  executable: string;
  python: string;
  project: string;
}

export interface RubyBuilderConfig {
  /** Backend mode: "spinel" (Matz's Ruby AOT compiler), "wrapper", or "gem". Defaults to "spinel". */
  mode?: "spinel" | "wrapper" | "gem";
  /** Optional explicit path to the spinel / ruby executable. */
  executable?: string;
  /** Optional RBS signature directory passed via `--rbs <dir>` to Spinel. */
  rbsDir?: string;
  /** Integer overflow policy for Spinel: "raise" | "wrap" | "promote". */
  intOverflow?: "raise" | "wrap" | "promote";
  /** Optional explicit Spinel `--target=<triple>` (e.g. "wasm32-wasi"). */
  target?: string;
}

export interface BuilderConfig {
  tool?: BuilderTool;
  argv?: string;
  manifestPath?: string;
  package?: string;
  target?: string;
  out?: string;
  entry?: string;
  dir?: string;
  sources?: string[];
  uv?: UvBuilderConfig;
  ruby?: RubyBuilderConfig;
  env?: Record<string, string>;
  flags?: string[];
  /** Custom JS/TS build function executed by VaelJS when building this artifact. */
  run?: (ctx: BuildHookContext) => void | Promise<void>;
}

export interface NpmPlatform {
  os: string;
  cpu: string;
}

export interface ArtifactConfig {
  id: string;
  path: string;
  matrix?: boolean;
  target?: TargetConfig;
  rebuild?: boolean;
  build?: BuilderConfig | ((ctx: BuildHookContext) => void | Promise<void>);
  debArchitecture?: string;
  debArchitectures?: Record<string, string>;
  debTargetNeutral?: boolean;
  rpmArchitecture?: string;
  rpmArchitectures?: Record<string, string>;
  rpmTargetNeutral?: boolean;
  pacmanArchitecture?: string;
  pacmanArchitectures?: Record<string, string>;
  pacmanTargetNeutral?: boolean;
  npmOs?: string;
  npmCpu?: string;
  npmPlatforms?: Record<string, NpmPlatform>;
}

export interface ExtraFileConfig {
  src: string;
  dst?: string;
  mode?: number;
}

export interface DebMetadata {
  architecture?: string;
  architectures?: Record<string, string>;
  maintainer: string;
  description: string;
  homepage?: string;
  section?: string;
  priority?: string;
  depends?: string[];
}

export interface RpmMetadata {
  architecture?: string;
  architectures?: Record<string, string>;
  release: string;
  license: string;
  summary: string;
  requires?: string[];
}

export interface PacmanMetadata {
  architecture?: string;
  architectures?: Record<string, string>;
  description: string;
  url?: string;
  license?: string;
  depends?: string[];
  /** Packaging backend: "makepkg" (default) or "native" (pure-Rust .pkg.tar.zst/.gz) or "pkgbuild" (PKGBUILD + .SRCINFO only). */
  backend?: "makepkg" | "native" | "pkgbuild";
}

export interface BrewPlatformSpec {
  url: string;
  sha256: string;
  os: "macos" | "linux";
  arch: "x86_64" | "arm64";
}

export interface BrewMetadata {
  url?: string;
  sha256?: string;
  os?: "macos" | "linux";
  arch?: "x86_64" | "arm64";
  bin: string;
  description: string;
  homepage: string;
  license: string;
  /** Multi-platform entries emitting `on_macos` / `on_linux` + `on_arm` / `on_intel` blocks. */
  platforms?: BrewPlatformSpec[];
  /** Optional Homebrew Cask mode ("formula" | "cask"). */
  kind?: "formula" | "cask";
  /** Optional cask app bundle name (e.g. "MyApp.app"). */
  app?: string;
  /** Optional test snippet for Homebrew formula. */
  test?: string;
  /** Optional caveats text. */
  caveats?: string;
}

export interface WingetInstallerEntry {
  architecture: "x86" | "x64" | "arm" | "arm64";
  installerType: "exe" | "msi" | "msix" | "appx" | "zip" | "portable";
  url: string;
  sha256: string;
  nestedInstallerRelativeFilePath?: string;
  portableCommandAlias?: string;
}

export interface WingetMetadata {
  identifier: string;
  locale: string;
  publisher: string;
  name: string;
  license: string;
  description: string;
  url?: string;
  sha256?: string;
  architecture?: "x86" | "x64" | "arm" | "arm64";
  installerType?: "exe" | "msi" | "msix" | "appx" | "zip" | "portable";
  /** Multi-installer list; when provided, emits multi-file WinGet 1.10 manifests (version, installer, locale). */
  installers?: WingetInstallerEntry[];
  homepage?: string;
  publisherUrl?: string;
  tags?: string[];
}

export interface ScoopArchSpec {
  url: string;
  sha256: string;
  bin?: string;
}

export interface ScoopMetadata {
  url?: string;
  sha256?: string;
  architecture?: "32bit" | "64bit" | "arm64";
  architectures?: Record<string, ScoopArchSpec>;
  bin: string;
  description: string;
  homepage: string;
  license: string;
  checkverUrl?: string;
  autoupdateUrl?: string;
}

export interface ChocoMetadata {
  id?: string;
  title?: string;
  authors: string;
  description: string;
  summary?: string;
  projectUrl?: string;
  licenseUrl?: string;
  tags?: string[];
  /** Optional remote installer URL + sha256 (generates chocolateyinstall.ps1 download) instead of embedded binaries. */
  url?: string;
  sha256?: string;
  url64?: string;
  sha256_64?: string;
  checksumType?: "sha256" | "sha512";
  /** Emit only nuspec+scripts directory ("source") or pure-Rust .nupkg ("nupkg", default). */
  outputMode?: "nupkg" | "source";
}

export interface MsiMetadata {
  productName: string;
  manufacturer: string;
  upgradeCode: string;
  architecture?: "x64" | "x86" | "arm64";
  installDir?: string;
  addToPath?: boolean;
  licenseRtf?: string;
  /** "wxs" writes WiX v4 .wxs source; "wix" invokes `wix build` to produce `.msi`. */
  mode?: "wxs" | "wix";
  wixBinary?: string;
}

export interface MsixMetadata {
  identityName: string;
  publisher: string;
  publisherDisplayName: string;
  displayName: string;
  description: string;
  architecture?: "x64" | "x86" | "arm64" | "neutral";
  executable: string;
  minVersion?: string;
  maxVersionTested?: string;
  /** "manifest" writes AppxManifest.xml; "archive" writes OPC ZIP .msix/.appx (default); "makeappx" invokes makeappx. */
  mode?: "archive" | "manifest" | "makeappx";
  makeappxBinary?: string;
}

export interface FlatpakMetadata {
  appId: string;
  runtime: string;
  runtimeVersion: string;
  sdk: string;
  command: string;
  summary: string;
  description?: string;
  license?: string;
  homepage?: string;
  finishArgs?: string[];
  categories?: string[];
  /** "manifest" writes Flatpak YAML + .desktop + AppStream .metainfo.xml (default); "build" invokes flatpak-builder. */
  mode?: "manifest" | "build";
  flatpakBuilderBinary?: string;
}

export interface DockerMetadata {
  image: string;
  tags?: string[];
  baseImage?: string;
  entrypoint?: string[];
  cmd?: string[];
  workdir?: string;
  env?: Record<string, string>;
  labels?: Record<string, string>;
  expose?: number[];
  os?: string;
  arch?: string;
  /** "oci" emits pure-Rust OCI Image Layout v1.1 (default); "dockerfile" writes Dockerfile; "buildx" invokes docker buildx. */
  mode?: "oci" | "dockerfile" | "buildx";
  dockerBinary?: string;
}

export interface PortsMetadata {
  category: string;
  maintainer: string;
  comment: string;
  description: string;
  masterSites: string;
  distfile?: string;
  sha256?: string;
  size?: number;
  license?: string;
  homepage?: string;
  bin?: string[];
}

export interface NpmMetadata {
  os?: string;
  cpu?: string;
  platforms?: Record<string, NpmPlatform>;
  bin: string;
  scope?: string;
  description?: string;
  license?: string;
  /** Optional meta-package generator referencing platform packages via optionalDependencies. */
  metaPackage?: boolean;
}

export interface NugetMetadata {
  project: string;
  executable: string;
  packageId: string;
  packages?: string;
}

export interface CargoBinstallMetadata {
  target: string;
}

export interface RemoteInstallerMetadata {
  url: string;
  sha256: string;
  name: string;
}

export interface VpkgMetadata {
  /** Package identifier override (defaults to lowercased project.name, with target suffix for matrix packages). */
  id?: string;
  /** Human-readable display name override (defaults to project.name). */
  name?: string;
  /** Package kind: "package" (default), "meta" (metapackage), or "external" (upstream archive). */
  kind?: "package" | "meta" | "external";
  /** Output mode: "archive" (default .vpkg .tar.zst) or "manifest" (standalone .toml). */
  outputMode?: "archive" | "manifest";
  /** Optional path to a hand-authored vpkg.toml / .yaml / .json manifest. */
  manifest?: string;
  /** Optional source directory containing vpkg.toml, files/, and scripts/ to pack verbatim. */
  sourceDir?: string;
  description?: string;
  homepage?: string;
  license?: string;
  authors?: string[];
  tags?: string[];
  /** Optional constrained vaeljs-lite install script file on disk. */
  installScript?: string;
  /** Optional constrained vaeljs-lite uninstall script file on disk. */
  uninstallScript?: string;
  /** Optional directory of script modules to embed under scripts/. */
  scriptsDir?: string;
  /** Optional directory of extra payload files to embed under files/. */
  filesDir?: string;
  /** Zstandard compression level (defaults to 3). */
  compressionLevel?: number;
  /** Explicit Vaelget [demands] capability declaration. */
  demands?: Record<string, unknown>;
  /** Conditional Vaelget [[dependencies]] list. */
  dependencies?: Array<Record<string, unknown>>;
  /** Metapackage [[targets]] list (kind = "meta"). */
  targets?: Array<Record<string, unknown>>;
  /** External software [[sources]] list (kind = "external"). */
  sources?: Array<Record<string, unknown>>;
  /** Declarative Vaelget [install] block. */
  install?: Record<string, unknown>;
}

export interface MacosPkgMetadata {
  /** Reverse-DNS package identifier (e.g. "dev.neotales.myapp"). */
  identifier: string;
  /** Target macOS installation prefix (defaults to "/usr/local/bin"). */
  installLocation?: string;
  /** Installer UI display title (defaults to project.name). */
  title?: string;
  /** Minimum macOS version (e.g. "13.0"). */
  minOsVersion?: string;
  /** Allowed host architectures ("arm64", "x86_64"). */
  hostArchitectures?: Array<"arm64" | "x86_64">;
  /** Optional preinstall script file path. */
  preinstall?: string;
  /** Optional postinstall script file path. */
  postinstall?: string;
  /** Optional Apple Developer ID Installer signing identity (pkgbuild mode). */
  signIdentity?: string;
  /** "bundle" (default, cross-platform .pkg.tar.gz with Distribution.xml + PackageInfo) or "pkgbuild" (macOS native .pkg). */
  mode?: "bundle" | "pkgbuild";
  pkgbuildBinary?: string;
  productbuildBinary?: string;
}

export type PackageFormat =
  | "tar"
  | "tar.gz"
  | "tar.xz"
  | "tar.zst"
  | "zip"
  | "binary"
  | "install.sh"
  | "install.ps1"
  | "remote-sh"
  | "remote-ps1"
  | "deb"
  | "rpm"
  | "pacman"
  | "flatpak"
  | "msi"
  | "wix"
  | "msix"
  | "appx"
  | "choco"
  | "chocolatey"
  | "winget"
  | "scoop"
  | "brew"
  | "ports"
  | "vpkg"
  | "ngp"
  | "macos-pkg"
  | "docker"
  | "oci"
  | "npm"
  | "nuget"
  | "cargo-binstall"
  | "custom";

export interface PackageConfig {
  format?: PackageFormat;
  artifacts: string[];
  target?: TargetConfig;
  nameTemplate?: string;
  wrapInDirectory?: boolean | string;
  files?: ExtraFileConfig[];
  formatOverrides?: Array<{ os: string; format: PackageFormat }>;
  /** Custom JS/TS packager function executed by VaelJS for this package entry. */
  run?: (ctx: PackageHookContext) => void | Promise<void>;
  deb?: DebMetadata;
  rpm?: RpmMetadata;
  pacman?: PacmanMetadata;
  flatpak?: FlatpakMetadata;
  msi?: MsiMetadata;
  msix?: MsixMetadata;
  choco?: ChocoMetadata;
  winget?: WingetMetadata;
  scoop?: ScoopMetadata;
  brew?: BrewMetadata;
  ports?: PortsMetadata;
  vpkg?: VpkgMetadata;
  macosPkg?: MacosPkgMetadata;
  docker?: DockerMetadata;
  npm?: NpmMetadata;
  nuget?: NugetMetadata;
  cargoBinstall?: CargoBinstallMetadata;
  remoteInstaller?: RemoteInstallerMetadata;
}

export interface ChecksumConfig {
  algorithms: Array<"sha1" | "sha256" | "sha384" | "sha512" | "blake2b" | "blake2s" | "blake3">;
  split?: boolean;
  nameTemplate?: string;
}

export interface SbomConfig {
  formats: Array<"spdx" | "cyclonedx">;
  author?: string;
  namespacePrefix?: string;
  includeCargoLock?: string;
}

export interface ChangelogGroup {
  title: string;
  regexp?: string;
  order?: number;
}

export interface ChangelogConfig {
  disable?: boolean;
  sort?: "asc" | "desc";
  header?: string;
  footer?: string;
  exclude?: string[];
  include?: string[];
  groups?: ChangelogGroup[];
}

export interface SignConfig {
  mode: "gpg" | "command" | "cosign";
  cmd?: string;
  args?: string[];
  artifacts?: "all" | "checksum" | "package";
  signatureExt?: string;
}

export interface UniversalBinaryConfig {
  id: string;
  nameTemplate?: string;
  artifacts: string[];
  output: string;
}

export interface SnapshotConfig {
  versionTemplate?: string;
}

export interface NightlyConfig {
  versionTemplate?: string;
  tagTemplate?: string;
}

export interface MonorepoConfig {
  dir?: string;
  tagPrefix?: string;
}

export interface AnnounceConfig {
  enabled?: boolean;
  titleTemplate?: string;
  messageTemplate?: string;
  channels?: Array<{
    provider: "slack" | "discord" | "teams" | "mattermost" | "mastodon" | "bluesky" | "telegram" | "webhook";
    webhookUrlEnv?: string;
    tokenEnv?: string;
    endpoint?: string;
    channel?: string;
    chatId?: string;
  }>;
}

export interface HooksConfig {
  before?: string[];
  after?: string[];
  amendPlan?: (plan: Record<string, unknown>, ctx: ConfigContext) => Record<string, unknown> | void;
  beforeBuild?: (plan: Record<string, unknown>, ctx: ConfigContext) => void | Promise<void>;
  afterBuild?: (plan: Record<string, unknown>, ctx: ConfigContext) => void | Promise<void>;
  beforePackage?: (plan: Record<string, unknown>, ctx: ConfigContext) => void | Promise<void>;
  afterPackage?: (plan: Record<string, unknown>, ctx: ConfigContext) => void | Promise<void>;
}

export interface VpackConfig {
  schema?: 1;
  project: ProjectConfig;
  dist?: string;
  /** Architecture naming preset for emitted filenames and templates (defaults to `"vael"`: `amd64`, `arm64`, `x86`, ...). */
  archPreset?: ArchPreset;
  /** Per-architecture output label overrides (e.g. `{ amd64: "x64", x86: "ia32" }`). */
  archOverrides?: Record<string, string>;
  includes?: string[];
  monorepo?: MonorepoConfig;
  targets?: TargetConfig[];
  artifacts?: ArtifactConfig[];
  packages?: PackageConfig[];
  checksums?: ChecksumConfig;
  sbom?: SbomConfig;
  changelog?: ChangelogConfig;
  sign?: SignConfig;
  universalBinaries?: UniversalBinaryConfig[];
  snapshot?: SnapshotConfig;
  nightly?: NightlyConfig;
  hooks?: HooksConfig;
  announce?: AnnounceConfig;
}

export type VpackConfigFactory = (ctx: ConfigContext) => VpackConfig | Promise<VpackConfig>;

/** Identity helper providing full TypeScript type checking and autocomplete for `vpack.ts`. */
export declare function defineConfig(config: VpackConfig): VpackConfig;
export declare function defineConfig(factory: VpackConfigFactory): VpackConfigFactory;

declare global {
  function defineConfig(config: VpackConfig): VpackConfig;
  function defineConfig(factory: VpackConfigFactory): VpackConfigFactory;
  const vpack: {
    readonly defineConfig: typeof defineConfig;
    readonly context: ConfigContext;
  };
}
