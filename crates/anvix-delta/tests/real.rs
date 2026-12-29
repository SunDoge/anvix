#![cfg(feature = "generate")]
use anvix_delta::{Algorithm::*, apply, create};
#[test]
#[ignore = "requires local previous and current release paths"]
fn compare_releases() {
    let old = std::env::var("OLD").unwrap();
    let new = std::env::var("NEW").unwrap();
    for alg in [Zstd, Bsdiff] {
        let tmp = tempfile::tempdir().unwrap();
        let patch = tmp.path().join("patch");
        let start = std::time::Instant::now();
        create(&old, &new, &patch, alg).unwrap();
        eprintln!(
            "{alg:?} {} bytes in {:?}",
            patch.metadata().unwrap().len(),
            start.elapsed()
        );
        let start = std::time::Instant::now();
        assert_eq!(
            apply(&old, &patch, tmp.path().join("restored")).unwrap(),
            alg
        );
        eprintln!("restored in {:?}", start.elapsed());
    }
}
