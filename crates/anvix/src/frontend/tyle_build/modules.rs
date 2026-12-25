//! Resolve Tyle's package imports inside one Anvix build package.
use super::*;
use std::io::Read as _;

pub(super) const ENTRY: &str = "build";

pub(super) struct Modules<'a> {
    entry: &'a Path,
    remaining: usize,
}

impl<'a> Modules<'a> {
    pub(super) fn new(entry: &'a Path) -> Self {
        Self {
            entry,
            remaining: tyle::MAX_BYTES,
        }
    }

    fn read(&mut self, path: &Path) -> Result<(String, Vec<u8>)> {
        track(path, true);
        ensure!(
            fs::symlink_metadata(path)?.is_file(),
            "expected regular Tyle source {}",
            path.display()
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(self.remaining as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= self.remaining,
            "Tyle source size limit exceeded"
        );
        self.remaining -= bytes.len();
        track(path, true);
        Ok((path.display().to_string(), bytes))
    }

    fn sources(&mut self, id: &str) -> Result<tyle::Sources> {
        match id {
            ENTRY => {
                return Ok(vec![
                    self.read(self.entry)
                        .with_context(|| format!("reading {}", self.entry.display()))?,
                ]);
            }
            id if SDK.contains_key(id) => {
                let source = SDK[id].as_bytes().to_vec();
                ensure!(
                    source.len() <= self.remaining,
                    "Tyle source size limit exceeded"
                );
                self.remaining -= source.len();
                return Ok(vec![(format!("<{id}>"), source)]);
            }
            _ => {}
        }
        let local = id.strip_prefix("local/").context("unknown Tyle package")?;
        let mut dir = self
            .entry
            .parent()
            .context("missing build package directory")?
            .to_path_buf();
        for segment in local.split('/') {
            ensure!(
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|b| b == b'_' || b.is_ascii_alphanumeric()),
                "invalid Tyle package path"
            );
            dir.push(segment);
            track(&dir, false);
            ensure!(
                !files::ignored(Path::new(segment))
                    && fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()),
                "expected local Tyle module directory {}",
                dir.display()
            );
        }
        let mut paths = Vec::new();
        for item in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
            let path = item?.path();
            if path.extension().is_some_and(|ext| ext == "tyl")
                && path
                    .file_name()
                    .is_some_and(|name| name != "BUILD.tyl" && name != "WORKSPACE.tyl")
            {
                ensure!(paths.len() < 1024, "too many Tyle module sources");
                paths.push(path);
            }
        }
        paths.sort();
        let sources = paths
            .iter()
            .map(|path| {
                self.read(path)
                    .with_context(|| format!("reading {}", path.display()))
            })
            .collect();
        track(&dir, false);
        sources
    }
}

impl tyle::Loader for Modules<'_> {
    fn host_types(&self, id: &str) -> bool {
        id == "anvix/core"
    }
    fn resolve(&mut self, _: &str, specifier: &str) -> std::result::Result<String, String> {
        match specifier {
            spec if SDK.contains_key(spec) => Ok(spec.into()),
            specifier if specifier.starts_with("local/") => Ok(specifier.into()),
            _ => Err(r#"expected a "local/<module>" or "anvix/<module>" specifier"#.into()),
        }
    }

    fn load(&mut self, id: &str) -> std::result::Result<tyle::Sources, String> {
        self.sources(id).map_err(|err| format!("{err:#}"))
    }
}

fn track(path: &Path, file: bool) {
    incremental::track(|state| {
        if files::ignored(path) {
            return None;
        }
        if file {
            state.file(path)
        } else {
            state.add(path)
        }
    });
}
