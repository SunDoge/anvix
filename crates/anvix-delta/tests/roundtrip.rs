#![cfg(feature = "generate")]
use anvix_delta::{Algorithm::*, apply, create};
use std::fs;

#[test]
fn delta_roundtrip() -> anyhow::Result<()> {
    for algorithm in [Bsdiff, Zstd] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let (old, new) = (dir.join("old"), dir.join("new"));
        fs::create_dir(&old)?;
        fs::create_dir_all(new.join("bin"))?;
        let mut bytes = Vec::new();
        for i in 0..1024u32 {
            bytes.extend_from_slice(blake3::hash(&i.to_le_bytes()).as_bytes());
        }
        fs::write(old.join("app"), &bytes)?;
        fs::write(old.join("lib"), &bytes)?;
        fs::write(old.join("deleted"), "removed")?;
        fs::write(new.join("bin/moved"), &bytes)?;
        bytes[4096] ^= 1;
        fs::write(new.join("app"), &bytes)?;
        fs::write(new.join("extra"), "added")?;
        fs::write(new.join("empty"), "")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(new.join("app"), fs::Permissions::from_mode(0o755))?;
        }
        let patch = dir.join("change");
        create(&old, &new, &patch, algorithm)?;
        let encoded = fs::read(&patch)?;
        assert!(
            encoded.len() < 4096,
            "{algorithm:?} produced {} bytes",
            encoded.len()
        );
        let again = dir.join("again");
        create(&old, &new, &again, algorithm)?;
        assert_eq!(encoded, fs::read(&again)?);
        let out = dir.join("out");
        assert_eq!(apply(&old, &patch, &out)?, algorithm);
        for name in ["app", "bin/moved", "extra", "empty"] {
            assert_eq!(fs::read(out.join(name))?, fs::read(new.join(name))?);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                out.join("app").metadata()?.permissions().mode() & 0o777,
                0o755
            );
        }
        assert!(!out.join("deleted").exists());
        assert!(!out.join("lib").exists());
        assert!(apply(&old, &patch, &out).is_err());
        let fail = dir.join("failed");
        assert!(apply(&new, &patch, &fail).is_err());
        assert!(apply(&old, &patch, old.join("output")).is_err());
        for invalid in [&encoded[..12], &encoded[1..]] {
            fs::write(&again, invalid)?;
            assert!(apply(&old, &again, &fail).is_err());
            assert!(!fail.exists());
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn links_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("base");
    fs::create_dir(&base).unwrap();
    std::os::unix::fs::symlink("missing", base.join("link")).unwrap();
    assert!(create(&base, &base, tmp.path().join("out"), Zstd).is_err());
}
