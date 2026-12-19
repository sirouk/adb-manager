# Release signing

Release artifacts can be signed with the project's minisign/Ed25519 key
(the same format Tauri uses for updater signatures). The **public key** is
committed at [`signing/adb-manager.pub`](signing/adb-manager.pub); the private
key never belongs in the repository.

## Public key

```
untrusted comment: minisign public key: 37D2E965025126FA
RWT6JlECZenSN9ncQ11/BykLoAGcIWywrOxPhNALKXtw6QiNY7KPwWKJ
```

Key ID `fa26510265e9d237`, Ed25519. `signing/adb-manager.pub` stores the same
key base64-encoded (as Tauri's signer emits it).

## Verifying a download

Every signed artifact ships with a neighbouring `.sig` file (for example
`ADB-Manager-windows-x64.exe.sig`). Verify with Node 18+ and no dependencies:

```sh
node scripts/verify-release.mjs path/to/ADB-Manager-windows-x64.exe
# OK: path/to/ADB-Manager-windows-x64.exe
#     timestamp:…  file:…
#     key fa26510265e9d237 · fingerprint …
```

The verifier checks the Ed25519 signature over the file, the key ID, and the
trusted-comment signature. `node scripts/verify-release.mjs --check-key` prints
the key fingerprint.

## Signing locally

```sh
TAURI_SIGNING_PRIVATE_KEY_PATH="$HOME/.config/adb-manager/release-signing.key" \
TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$(cat "$HOME/.config/adb-manager/release-signing.password")" \
  npx tauri signer sign path/to/artifact
# creates path/to/artifact.sig
```

## Signing in GitHub Actions

Add two repository secrets (Settings → Secrets and variables → Actions):

- `TAURI_SIGNING_PRIVATE_KEY` — the contents of `release-signing.key`
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — its password

On a `v*` tag, `.github/workflows/release.yml` signs every artifact, writes
`SHA256SUMS.txt`, and attaches the files and `.sig` signatures to the release.
If the secrets are absent the workflow still publishes unsigned artifacts.

Keep the private key and password backed up somewhere safe (password manager):
signing keys cannot be recovered, and losing them means publishing under a new
key ID.
