/// <reference path="../../types/vpack.d.ts" />

// Place prebuilt binaries at the paths below, then run `vpack package`.
// Publish dist/ under tag v1.2.3. A server using version: "latest" must
// additionally publish latest.txt at the release root, containing v1.2.3.
const version = "1.2.3";
const installer = {
  baseUrl: "https://github.com/acme/demo-tool/releases/download",
  targets: ["linux-amd64-glibc", "macos-arm64", "windows-amd64"],
};

export default defineConfig({
  project: { name: "demo-tool", version },
  artifacts: [
    { id: "linux", path: "build/linux-amd64/demo-tool" },
    { id: "macos", path: "build/macos-arm64/demo-tool" },
    { id: "windows", path: "build/windows-amd64/demo-tool.exe" },
  ],
  packages: [
    { format: "tar.gz", artifacts: ["linux"], nameTemplate: `demo-tool-${version}-linux-amd64-glibc` },
    { format: "tar.gz", artifacts: ["macos"], nameTemplate: `demo-tool-${version}-macos-arm64` },
    { format: "zip", artifacts: ["windows"], nameTemplate: `demo-tool-${version}-windows-amd64` },
    { format: "remote-sh", artifacts: [], remoteInstaller: installer },
    { format: "remote-ps1", artifacts: [], remoteInstaller: installer },
  ],
  checksums: { algorithms: ["sha256"], nameTemplate: "SHA256SUMS.txt" },
});
