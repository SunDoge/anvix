use std::{fs, process::Command};

#[test]
fn tyle_check_compiles_without_running_and_rejects_invalid_types() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("demo.tyl");
    let check = |src: &str| {
        fs::write(&file, src).unwrap();
        Command::new(env!("CARGO_BIN_EXE_anvix"))
            .args(["tyle", "check"])
            .arg(&file)
            .output()
            .unwrap()
    };
    let valid = check("pub fn answer() -> i64 { return 42; }");
    assert!(valid.status.success(), "{valid:?}");
    assert!(check("fn main() -> i64 { return 1 / 0; }").status.success());
    let invalid = check("fn main() -> i64 { return true; }");
    assert!(!invalid.status.success());
    let error = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        error.contains("demo.tyl") && error.contains("E2"),
        "{error}"
    );
}
