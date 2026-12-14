// Read the exact declarations packaged by the pinned tsrs version on the host.
// Each file has its own frame so the target loads only the requested lib graph.
use std::{env, fs, path::PathBuf};
use tsrs_vfs::{FS, bundled, vfstest};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let libs = bundled::embed::wrap_fs(vfstest::from_map(Vec::<(String, String)>::new(), true));
    let mut encoder = mzstd::Compressor::new(Default::default()).unwrap();
    let mut index = String::from("[\n");
    for name in bundled::LIB_NAMES {
        let text = libs.read_file(&format!("bundled:///libs/{name}")).unwrap();
        let file = format!("{name}.zst");
        fs::write(out.join(&file), encoder.compress(text.as_bytes()).unwrap()).unwrap();
        index.push_str(&format!(
            "Library::new({name:?}, include_bytes!({file:?}), {}),\n",
            text.len()
        ));
    }
    index.push(']');
    fs::write(out.join("libraries.rs"), index).unwrap();
}
