# anvix-update

Verify release metadata and downloaded artifacts independently of the Anvix CLI. Pin this crate by path or Git revision in the SDK. Default features support verification. Only the publisher needs the `sign` feature.

## Client flow

Embed the trusted Ed25519 public key as SPKI PEM. Pass the exact downloaded JSON and its detached 64-byte signature to `verify`. Limit downloads to 64 KiB for the manifest and 64 bytes for the signature. Keep the expected app ID, platform and installed version local.

```rust
use anvix_update::{verify, Version};
use std::{fs::File, path::Path};

fn check_download(
    public_pem: &str,
    json: &[u8],
    signature: &[u8],
    previous_package: Option<&Path>,
    download: impl FnOnce(&str, u64) -> anyhow::Result<File>,
) -> anyhow::Result<()> {
    let installed = Version::parse("0.1.5")?;
    let release = verify(public_pem, json, signature,
        "plicowarden", "windows-x86_64", &installed)?;
    let base = previous_package.map(|p| anvix_update::sha256(File::open(p)?)).transpose()?;
    let asset = release.select(&installed, base.as_deref());
    let file = download(&asset.filename, asset.size)?;
    asset.verify(file)?;
    Ok(())
}
```

Fetch the asset from a configured mirror, encoding its filename as a single URL path segment. Start reading at byte zero. For a verified delta, use `anvix_delta::apply` with the exact previous package, then call `release.full.verify` on the reconstructed file. If a delta fails, fetch and verify the full artifact using the same authenticated metadata. Never fall back to unauthenticated checksums. Keep verified files under application control until installation.

## Wire format

The Ed25519 signature covers the exact UTF-8 bytes including the trailing newline. The release object contains `format` (`anvix-update-v1`), `app`, `platform`, SemVer `version`, `full` and optional `delta`. Both `full` and `delta.artifact` have `filename`, byte `size` and lowercase hex `sha256`. A delta also has `from_version`, `base_sha256` and `algorithm` (`bsdiff` or `zstd`). The SDK should use `verify` as its entry point. Parsing JSON alone does not authenticate it.

The caller supplies the trusted version floor. Use a persistent high-water mark if required. This single-key scheme does not implement metadata expiration, threshold signatures or key rotation.
