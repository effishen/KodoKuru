# How to release KodoKuru

## Automatic source releases

Each push to `main`, including a Kido update, publishes a GitHub prerelease tagged `source-v<version>-<commit>`. It includes the source archive and its SHA-256 digest. The workflow verifies the published tag, notes and download. To retry a failed publication, rerun the job for that commit. The launcher uses Git for source updates.

## Signed binary releases

A running KodoKuru installs a downloaded release **only** if all these conditions are true:

- Its `release-manifest.json` has a valid **Ed25519** signature and a valid **ML-DSA-65** signature. The two signatures are necessary.
- The signatures come from a key that is in the running binary.
- The release is not older than the version that runs now, or than a version that KodoKuru accepted before.
- The manifest gives the exact size and the SHA-256 of the archive.

KodoKuru does not trust the download location (GitHub).

If no key is set up, a build trusts no keys, and it never updates itself from downloads. A source checkout updates with `git pull` through `kodokuru.sh`.

## Setup (one time)

1. On a trusted machine, make the signing key. The private key file gets mode 0600.

   ```sh
   kodokuru release keygen --id kk-2026 --out ~/kodokuru-release-key.json
   ```

2. Add the public key that the command shows to `assets/release-keys.json` (a JSON array). Commit the file. All builds after this commit trust that key.
3. Put the **content** of the private key file into the repository secret `KODOKURU_RELEASE_KEY` (Settings → Secrets and variables → Actions). Keep an offline backup. Delete all other copies.

## How to publish a release

1. Increase `version` in `Cargo.toml` and commit.
2. Push a tag `v<version>`.

The release workflow builds the static binaries. It signs one manifest for all of them, verifies the manifest and publishes all files. If the secret is missing, the workflow fails. The workflow publishes binaries only after it verifies both signatures.

## How to replace or revoke a key

1. Make a new key.
2. Publish a release that you sign with the **current** key. In its manifest, put the new key in `add_keys`. To stop the use of the old key, also put the id of the old key in `revoke_keys`.
3. Add the new public key to `assets/release-keys.json`. Thus new installations trust it.

A client that verifies that manifest records the change in `update-state.json` in its home folder.

## How to verify a release manually

```sh
kodokuru release verify --dir ./downloaded-release
```
