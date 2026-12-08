// Vaelspire manifest-only (`kind = "external"`): pulls upstream release tarball
// with mandatory SHA-256 verification and declares OS service demands.

export default defineConfig({
  project: {
    name: "vaelspire",
    version: "0.5.0",
    description: "Workload identity and OIDC attestation daemon",
    homepage: "https://github.com/neotales/vaelspire",
    license: "MIT",
  },
  dist: "dist",
  artifacts: [],
  packages: [
    {
      format: "vpkg",
      artifacts: [],
      vpkg: {
        id: "vaelspire",
        kind: "external",
        outputMode: "manifest",
        tags: ["security", "oidc", "daemon"],
        demands: { services: true },
        sources: [
          {
            os: "linux",
            arch: "x86_64",
            github: {
              repo: "neotales/vaelspire",
              tag: "v0.5.0",
              asset: "vaelspire-0.5.0-linux-x86_64.tar.gz",
            },
            sha256: "4444444444444444444444444444444444444444444444444444444444444444",
            format: "tar.gz",
            verifyBin: "vaelspire",
          },
        ],
        install: {
          bins: [{ src: "vaelspire", name: "vaelspire" }],
          services: [
            {
              name: "agent",
              description: "Vaelspire Agent",
              exec: "bin:vaelspire",
              args: ["agent", "--foreground"],
              trigger: { kind: "always", keepAlive: true },
              enable: true,
            },
          ],
        },
      },
    },
  ],
});
