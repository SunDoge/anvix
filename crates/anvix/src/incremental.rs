use super::*;
#[cfg(target_os = "linux")]
pub use platform::changes::{Workspace, epoch, structure};
use std::{cell::RefCell, io};

#[cfg(not(target_os = "linux"))]
pub fn epoch() -> Option<u64> {
    None
}
#[cfg(not(target_os = "linux"))]
pub fn structure() -> Option<u64> {
    None
}

// Verify external configuration, tool choices and explicit dependencies even
// when no local event fired. Missing files are negative dependencies.
#[derive(Default)]
pub struct Snapshot(BTreeMap<PathBuf, Option<[u8; 56]>>);
fn stat(p: &Path) -> io::Result<Option<[u8; 56]>> {
    match p.metadata() {
        Ok(m) => Ok(Some(fingerprint::stamp(&m))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
impl Snapshot {
    pub fn add(&mut self, path: &Path) -> Option<()> {
        self.record(path, stat(path).ok()?)
    }
    pub fn file(&mut self, path: &Path) -> Option<()> {
        let m = path.metadata().ok()?;
        if !m.is_file() || fingerprint::recent(&m) {
            return None;
        }
        self.record(path, Some(fingerprint::stamp(&m)))
    }
    fn record(&mut self, path: &Path, stamp: Option<[u8; 56]>) -> Option<()> {
        // Conflicting observations invalidate the whole analysis snapshot.
        if let Some(first) = self.0.get(path) {
            return (*first == stamp).then_some(());
        }
        self.0.insert(path.to_owned(), stamp);
        Some(())
    }
    #[cfg(target_os = "linux")]
    pub fn stamps(&self) -> BTreeMap<PathBuf, Option<[u8; 32]>> {
        self.0
            .iter()
            .map(|(path, stamp)| (path.clone(), stamp.map(|s| *blake3::hash(&s).as_bytes())))
            .collect()
    }
    pub fn valid(&self) -> bool {
        self.0
            .iter()
            .all(|(p, s)| stat(p).is_ok_and(|now| now == *s))
    }
}

thread_local! { static ANALYSIS: RefCell<Option<Snapshot>> = const {RefCell::new(None)}; }
#[cfg(target_os = "linux")]
pub fn start_analysis() {
    ANALYSIS.set(epoch().map(|_| Snapshot::default()));
}
#[cfg(target_os = "linux")]
pub fn finish_analysis() -> Option<Snapshot> {
    ANALYSIS.take()
}
pub fn track(f: impl FnOnce(&mut Snapshot) -> Option<()>) {
    ANALYSIS.with_borrow_mut(|state| {
        if let Some(snapshot) = state
            && f(snapshot).is_none()
        {
            *state = None;
        }
    });
}

// Cargo and GCC emit Make syntax. Only accept one rule and unambiguous
// escaping. An unfamiliar format always falls back to the compiler.
pub fn dependencies(path: &Path, target: &str) -> Option<Vec<PathBuf>> {
    let raw = fs::read_to_string(path).ok()?.replace("\\\n", " ");
    let line = raw.trim().strip_prefix(target)?.strip_prefix(':')?;
    if line.contains(['\n', '\r', '$', '#', ':']) {
        return None;
    }
    let mut paths = Vec::new();
    let mut word = String::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next()? {
                ' ' => word.push(' '),
                _ => return None,
            },
            ' ' | '\t' => {
                if !word.is_empty() {
                    paths.push(PathBuf::from(std::mem::take(&mut word)));
                }
            }
            _ => word.push(ch),
        }
    }
    if !word.is_empty() {
        paths.push(word.into());
    }
    (!paths.is_empty()).then_some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depfiles_reject_partial_or_ambiguous_rules() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let parse = |s: &str| {
            fs::write(file.path(), s).unwrap();
            dependencies(file.path(), "anvix")
        };
        assert_eq!(
            parse("anvix: a\\ b \\\n c.h\n"),
            Some(vec!["a b".into(), "c.h".into()])
        );
        for s in [
            "anvix:",
            "other: a",
            "anvix: a\nb: c",
            "anvix: a\\",
            "anvix: $(X)",
        ] {
            assert!(parse(s).is_none());
        }
    }
}
