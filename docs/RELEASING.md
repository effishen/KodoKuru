# Releasing KodoKuru

Running copies of KodoKuru install a downloaded release **only** if its
`release-manifest.json` carries valid **Ed25519 and ML-DSA-65** signatures
(both required) from a key built into the running binary, is not older than
what is running or was accepted before, and lists the archive's exact size
and SHA-256. The download location (GitHub) is not trusted.

Until a key is set up, builds trust no keys and never self-update from
downloads; source checkouts update with `git pull` through `kodokuru.sh`.

## One-time setup

1. On a trusted machine, create the signing key (private file is mode 0600):

   ```sh
   kodokuru release keygen --id kk-2026 --out ~/kodokuru-release-key.json
   ```

2. Add the printed public key to `assets/release-keys.json` (a JSON array)
   and commit it. Builds from then on trust that key.
3. Store the **content** of the private key file as the repository secret
   `KODOKURU_RELEASE_KEY` (Settings → Secrets and variables → Actions). Keep an
   offline backup; delete other copies.

## Publishing

Bump `version` in `Cargo.toml`, commit, and push a tag `v<version>`. The
release workflow builds the static binaries, signs one manifest over all of
them, verifies it, and publishes everything. It fails if the secret is
missing, so unsigned releases are never published.

## Rotating or revoking a key

Create a new key and publish a release whose manifest lists it in
`add_keys` (and, to retire the old one, its id in `revoke_keys`), signed with
the **current** key. Clients that verify that manifest remember the change in
`update-state.json` in their home folder. Also add the new public key to
`assets/release-keys.json` so fresh installs trust it.

## Verifying by hand

```sh
kodokuru release verify --dir ./downloaded-release
```
