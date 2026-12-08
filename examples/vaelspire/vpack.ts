// Vaelspire: embedded binary `.vpkg` daemon with `[demands]` (`services = true`
// and private `data/keys` permissions), plus OCI container image and `.deb` package.

export default defineConfig({
  project: {
    name: "vaelspire",
    version: "0.5.0",
    description: "Workload identity and OIDC attestation daemon",
    homepage: "https://github.com/neotales/vaelspire",
    license: "MIT",
    maintainer: "Neotales <ops@neotales.dev>",
  },
  dist: "dist",
  artifacts: [
    {
      id: "vaelspire",
      path: "target/release/vaelspire",
      debArchitecture: "amd64",
      rpmArchitecture: "x86_64",
      build: { tool: "rust" },
    },
  ],
  packages: [
    {
      format: "vpkg",
      artifacts: ["vaelspire"],
      vpkg: {
        id: "vaelspire",
        tags: ["security", "oidc", "daemon"],
        demands: {
          services: true,
          folders: [
            { root: "data", path: "keys", allowChmod: true, allowAcl: true },
          ],
        },
        install: {
          dirs: [{ root: "data", path: "keys" }],
          bins: [{ src: "bin/vaelspire", name: "vaelspire" }],
          permissions: [
            { root: "data", path: "keys", preset: "private", recursive: true },
          ],
          services: [
            {
              name: "agent",
              description: "Vaelspire Workload Identity Agent",
              exec: "bin:vaelspire",
              args: ["agent", "--foreground"],
              workingDir: "data",
              trigger: { kind: "always", keepAlive: true },
              enable: true,
              startNow: false,
            },
          ],
        },
      },
    },
    {
      format: "oci",
      artifacts: ["vaelspire"],
      docker: {
        image: "ghcr.io/neotales/vaelspire",
        entrypoint: ["/usr/local/bin/vaelspire", "agent"],
        mode: "oci",
      },
    },
    {
      format: "deb",
      artifacts: ["vaelspire"],
      deb: {
        architecture: "amd64",
        maintainer: "Neotales <ops@neotales.dev>",
        description: "Vaelspire workload identity daemon",
      },
    },
  ],
});
