use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn roundtrip() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("old");
    let new = root.path().join("new");
    fs::create_dir(&old).unwrap();
    fs::create_dir_all(new.join("sub")).unwrap();
    fs::write(old.join("removed"), "gone").unwrap();
    fs::write(old.join("original"), "move").unwrap();
    fs::write(new.join("sub/moved"), "move").unwrap();
    fs::set_permissions(new.join("sub/moved"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(new.join("empty"), "").unwrap();
    let mut data = Vec::new();
    for i in 0..2048u32 {
        data.extend_from_slice(blake3::hash(&i.to_le_bytes()).as_bytes());
    }
    fs::write(old.join("app"), &data).unwrap();
    data[1500] ^= 1;
    fs::write(new.join("app"), data).unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_delta-bench"))
            .args([old, new])
            .status()
            .unwrap()
            .success()
    );
}
