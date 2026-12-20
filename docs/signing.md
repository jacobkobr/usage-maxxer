# Code signing and notarization

Development and CI builds are **unsigned**, and no paid credentials are required.

## Windows

Unsigned NSIS installers trigger SmartScreen ("Windows protected your PC" → More info → Run anyway). To sign:

1. Obtain an Authenticode certificate (OV or EV), or use Azure Trusted Signing.
2. Configure `bundle.windows.certificateThumbprint` (plus `digestAlgorithm` and `timestampUrl`) in `src-tauri/tauri.conf.json`, or a custom `signCommand`. See https://v2.tauri.app/distribute/sign/windows/.
3. Sign in the release workflow on a runner that has the certificate.

## macOS

Unsigned apps are blocked by Gatekeeper. To open one locally, right-click → Open, or run `xattr -dr com.apple.quarantine /Applications/usage-maxxer.app`.

To sign and notarize (requires an Apple Developer Program membership):

1. Export a "Developer ID Application" certificate as base64 `.p12` and add these repository secrets:
   - `APPLE_CERTIFICATE`
   - `APPLE_CERTIFICATE_PASSWORD`
   - `APPLE_SIGNING_IDENTITY`
2. For notarization, also add:
   - `APPLE_ID`
   - `APPLE_PASSWORD` (an app-specific password)
   - `APPLE_TEAM_ID`
3. The release workflow already passes these to `tauri build`. Tauri signs and notarizes automatically when they're present. See https://v2.tauri.app/distribute/sign/macos/.

Checksums (`SHA256SUMS.txt`) are attached to every draft release regardless of signing.

## Update signing (required for auto-update)

In-app updates are verified with a minisign key pair, which is separate from OS code signing:

- **Public key:** `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`.
- **Private key and password:** repository secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep an offline backup; if the key is lost, installed apps can't verify future updates.

The release workflow builds with `createUpdaterArtifacts` and publishes `latest.json`, which the app reads from `releases/latest/download/latest.json`. Local `npm run build` does not create update artifacts and needs no key.
