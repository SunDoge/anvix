#![doc = include_str!("../README.md")]
//! Authenticate the original JSON bytes before selecting or downloading an update.
//! Trust the public key bundled with the application, never one from the mirror.
#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey, pkcs8::DecodePublicKey};
pub use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;

const FORMAT: &str = "anvix-update-v1";
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    Bsdiff,
    Zstd,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    pub from_version: Version,
    pub base_sha256: String,
    pub algorithm: Algorithm,
    pub artifact: Artifact,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: String,
    pub app: String,
    pub platform: String,
    pub version: Version,
    pub full: Artifact,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<Delta>,
}

fn digest(mut reader: impl Read) -> Result<(u64, String)> {
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    let mut size = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex::encode(sha.finalize())))
}

/// Compute the original package digest for delta selection.
pub fn sha256(reader: impl Read) -> Result<String> {
    Ok(digest(reader)?.1)
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn identifier(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        && !s.ends_with('.')
}

impl Artifact {
    fn validate(&self) -> Result<()> {
        let name = &self.filename;
        ensure!(
            !name.is_empty()
                && name.len() <= 255
                && !name.ends_with([' ', '.'])
                && !name.starts_with(' ')
                && !name
                    .chars()
                    .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)),
            "invalid update filename"
        );
        ensure!(valid_hash(&self.sha256), "invalid artifact SHA-256");
        Ok(())
    }

    /// Check a downloaded stream or the full package reconstructed from a delta.
    pub fn verify(&self, reader: impl Read) -> Result<()> {
        let (size, hash) = digest(reader.take(self.size.saturating_add(1)))?;
        ensure!(
            size == self.size && hash == self.sha256,
            "update artifact size or SHA-256 mismatch"
        );
        Ok(())
    }
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        ensure!(self.format == FORMAT, "unsupported update format");
        ensure!(
            identifier(&self.app) && identifier(&self.platform),
            "invalid update app or platform"
        );
        self.full.validate()?;
        if let Some(d) = &self.delta {
            d.artifact.validate()?;
            ensure!(
                d.artifact.filename != self.full.filename,
                "duplicate update filename"
            );
            ensure!(valid_hash(&d.base_sha256), "invalid base SHA-256");
            ensure!(
                d.from_version.cmp_precedence(&self.version).is_lt(),
                "delta base version must precede release"
            );
        }
        Ok(())
    }

    /// Choose the full file unless the smaller delta matches both installed
    /// version and original package bytes. Pass None if the package is unavailable.
    pub fn select(&self, installed: &Version, base_sha256: Option<&str>) -> &Artifact {
        if let Some(d) = &self.delta
            && &d.from_version == installed
            && Some(d.base_sha256.as_str()) == base_sha256
            && d.artifact.size < self.full.size
        {
            &d.artifact
        } else {
            &self.full
        }
    }
}

/// Verify the detached 64-byte signature before parsing JSON. Reject a different
/// product, platform or a version no newer than the caller's trusted floor.
pub fn verify(
    public_key_pem: &str,
    json: &[u8],
    signature: &[u8],
    app: &str,
    platform: &str,
    installed: &Version,
) -> Result<Manifest> {
    ensure!(
        json.len() <= MAX_MANIFEST_BYTES,
        "oversized update manifest"
    );
    let public = VerifyingKey::from_public_key_pem(public_key_pem)
        .map_err(|_| anyhow::anyhow!("invalid Ed25519 public key"))?;
    let signature = Signature::from_slice(signature)
        .map_err(|_| anyhow::anyhow!("invalid signature length"))?;
    public
        .verify_strict(json, &signature)
        .map_err(|_| anyhow::anyhow!("invalid update signature"))?;
    let manifest: Manifest = serde_json::from_slice(json).context("invalid signed update JSON")?;
    manifest.validate()?;
    ensure!(
        manifest.app == app && manifest.platform == platform,
        "unexpected update app or platform"
    );
    ensure!(
        manifest.version.cmp_precedence(installed).is_gt(),
        "update version is not newer"
    );
    Ok(manifest)
}

#[cfg(feature = "sign")]
pub mod sign {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey, pkcs8::DecodePrivateKey};
    use std::{fs::File, path::Path};
    use zeroize::Zeroizing;

    pub struct Publisher {
        key: SigningKey,
        app: String,
        platform: String,
        version: Version,
    }
    impl Publisher {
        pub fn load(path: &Path, app: &str, platform: &str, version: Version) -> Result<Self> {
            ensure!(
                identifier(app) && identifier(platform),
                "invalid update app or platform"
            );
            let mut pem = Zeroizing::new(String::new());
            File::open(path)
                .context("cannot open update signing key")?
                .take(16384)
                .read_to_string(&mut pem)
                .context("cannot read update signing key")?;
            let key = SigningKey::from_pkcs8_pem(&pem)
                .map_err(|_| anyhow::anyhow!("expected an Ed25519 PKCS#8 PEM signing key"))?;
            Ok(Self {
                key,
                app: app.into(),
                platform: platform.into(),
                version,
            })
        }
        pub fn sign(&self, full: Artifact, delta: Option<Delta>) -> Result<(Vec<u8>, [u8; 64])> {
            let manifest = Manifest {
                format: FORMAT.into(),
                app: self.app.clone(),
                platform: self.platform.clone(),
                version: self.version.clone(),
                full,
                delta,
            };
            manifest.validate()?;
            let mut json = serde_json::to_vec_pretty(&manifest)?;
            json.push(b'\n');
            ensure!(
                json.len() <= MAX_MANIFEST_BYTES,
                "oversized update manifest"
            );
            let signature = self.key.sign(&json).to_bytes();
            Ok((json, signature))
        }
    }
    pub fn artifact(name: &str, reader: impl Read) -> Result<Artifact> {
        let (size, sha256) = digest(reader)?;
        Ok(Artifact {
            filename: name.into(),
            size,
            sha256,
        })
    }
}
