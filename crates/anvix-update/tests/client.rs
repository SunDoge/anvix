use anvix_update::{Version, verify};
use ed25519_dalek::{
    Signer, SigningKey,
    pkcs8::{EncodePublicKey, spki::der::pem::LineEnding},
};

#[test]
fn signed_metadata_requires_a_pinned_key_and_newer_version() -> anyhow::Result<()> {
    // Public deterministic test fixture, never a release credential.
    let key = SigningKey::from_bytes(&[1; 32]);
    let pem = key
        .verifying_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap();
    let other = SigningKey::from_bytes(&[2; 32])
        .verifying_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap();
    let installed = Version::parse("1.0.0")?;
    let check = |filename: &str, version: &str, public: &str| {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "format":"anvix-update-v1","app":"demo","platform":"linux-x86_64","version":version,
            "full":{"filename":filename,"size":3,"sha256":anvix_update::sha256(&b"abc"[..])?}
        }))?;
        verify(
            public,
            &bytes,
            &key.sign(&bytes).to_bytes(),
            "demo",
            "linux-x86_64",
            &installed,
        )
    };
    let manifest = check("demo.zip", "1.0.1", &pem)?;
    manifest.full.verify(&b"abc"[..])?;
    assert!(manifest.full.verify(&b"abd"[..]).is_err());
    assert!(manifest.full.verify(&b"abcd"[..]).is_err());
    assert!(check("demo.zip", "1.0.1", &other).is_err());
    for name in ["../escape", "a/b", "C:\\app", "..", "file:stream"] {
        assert!(check(name, "1.0.1", &pem).is_err());
    }
    for version in ["0.9.9", "1.0.0+rebuild", "1.0.0-rc.2"] {
        assert!(check("demo.zip", version, &pem).is_err());
    }
    Ok(())
}
