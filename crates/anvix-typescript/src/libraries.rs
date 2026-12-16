// Keep the upstream virtual paths stable for diagnostics and incremental data.
// Only declarations actually opened by the compiler are inflated, once per process.
use std::{sync::OnceLock, time::SystemTime};
use tsrs_vfs::{Entries, FS, FileInfo, FileMode};

pub const ROOT: &str = "bundled:///libs";
static LIBRARIES: [Library; tsrs_vfs::bundled::LIB_NAMES.len()] =
    include!(concat!(env!("OUT_DIR"), "/libraries.rs"));

struct Library {
    name: &'static str,
    frame: &'static [u8],
    size: usize,
    text: OnceLock<String>,
}

impl Library {
    const fn new(name: &'static str, frame: &'static [u8], size: usize) -> Self {
        Self {
            name,
            frame,
            size,
            text: OnceLock::new(),
        }
    }

    fn read(&self) -> String {
        self.text
            .get_or_init(|| {
                let bytes = mzstd::Decompressor::default()
                    .decompress(self.frame)
                    .expect("invalid embedded TypeScript library");
                String::from_utf8(bytes).expect("TypeScript library is not UTF-8")
            })
            .clone()
    }
}

fn lookup(path: &str) -> Option<&'static Library> {
    let name = path.strip_prefix(ROOT)?.strip_prefix('/')?;
    let index = LIBRARIES.binary_search_by_key(&name, |lib| lib.name).ok()?;
    Some(&LIBRARIES[index])
}

pub struct WithLibraries<T>(pub T, pub &'static [(&'static str, &'static str)]);

impl<T> WithLibraries<T> {
    fn sdk(&self, path: &str) -> Option<&'static str> {
        let file = path.strip_prefix("/src/anvix/")?;
        self.1
            .iter()
            .find_map(|(name, text)| (*name == file).then_some(*text))
    }
}

impl<T: FS> FS for WithLibraries<T> {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.0.use_case_sensitive_file_names()
    }

    fn file_exists(&self, path: &str) -> bool {
        if path.starts_with("bundled:///") {
            return lookup(path).is_some();
        }
        self.0.file_exists(path)
    }

    fn read_file(&self, path: &str) -> Option<String> {
        if path.starts_with("bundled:///") {
            return lookup(path).map(Library::read);
        }
        self.sdk(path)
            .map(str::to_owned)
            .or_else(|| self.0.read_file(path))
    }

    fn directory_exists(&self, path: &str) -> bool {
        if path.starts_with("bundled:///") {
            return matches!(path, ROOT | "bundled:///");
        }
        self.0.directory_exists(path)
    }

    fn get_accessible_entries(&self, path: &str) -> Entries {
        match path {
            ROOT => Entries {
                files: LIBRARIES.iter().map(|lib| lib.name.into()).collect(),
                ..Default::default()
            },
            "bundled:///" => Entries {
                directories: vec!["libs".into()],
                ..Default::default()
            },
            _ if path.starts_with("bundled:///") => Entries::default(),
            _ => self.0.get_accessible_entries(path),
        }
    }

    fn stat(&self, path: &str) -> Option<FileInfo> {
        if !path.starts_with("bundled:///") {
            let mut info = self.0.stat(path)?;
            if let Some(text) = self.sdk(path) {
                info.size = text.len() as i64;
            }
            return Some(info);
        }
        let (name, size, mode) = if self.directory_exists(path) {
            (path.trim_start_matches("bundled:///"), 0, FileMode::Dir)
        } else {
            let lib = lookup(path)?;
            (lib.name, lib.size as i64, FileMode::None)
        };
        Some(FileInfo {
            name: name.into(),
            size,
            mode,
            mod_time: None,
        })
    }
    fn realpath(&self, path: &str) -> String {
        if path.starts_with("bundled:///") {
            return path.into();
        }
        self.0.realpath(path)
    }
    fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
        writable(path)?;
        self.0.write_file(path, data)
    }
    fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
        writable(path)?;
        self.0.append_file(path, data)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        writable(path)?;
        self.0.remove(path)
    }
    fn chtimes(&self, path: &str, a: SystemTime, m: SystemTime) -> Result<(), String> {
        writable(path)?;
        self.0.chtimes(path, a, m)
    }
}

fn writable(path: &str) -> Result<(), String> {
    if path.starts_with("bundled:///") {
        return Err("read-only TypeScript library".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_packed_library_roundtrips() {
        // The reference data is linked into the test binary only.
        let original = tsrs_vfs::bundled::embed::wrap_fs(tsrs_vfs::vfstest::from_map(
            Vec::<(String, String)>::new(),
            true,
        ));
        for name in tsrs_vfs::bundled::LIB_NAMES {
            let path = format!("{ROOT}/{name}");
            let lib = lookup(&path).unwrap();
            let text = lib.read();
            assert_eq!(lib.size, text.len(), "{name}");
            assert!(
                original.read_file(&path).as_deref() == Some(&text),
                "{name}"
            );
        }
    }
}
