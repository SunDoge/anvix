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
    parse_dependencies(&fs::read_to_string(path).ok()?, target, cfg!(windows))
}

fn parse_dependencies(raw: &str, target: &str, windows: bool) -> Option<Vec<PathBuf>> {
    let raw = raw.replace("\\\r\n", " ").replace("\\\n", " ");
    let raw = raw.trim();
    let after = |name: &str| raw.strip_prefix(name)?.strip_prefix(':');
    let line = after(target).or_else(|| {
        let escaped = target.replace(' ', "\\ ");
        if !windows {
            return after(&escaped);
        }
        let normalized = target.replace('\\', "/");
        let escaped_normalized = normalized.replace(' ', "\\ ");
        [&escaped, &normalized, &escaped_normalized]
            .into_iter()
            .find_map(|name| after(name).or_else(|| after(&name.replace(':', "\\:"))))
    })?;
    if line.contains(['\n', '\r', '$', '#']) {
        return None;
    }
    let mut paths = Vec::new();
    let mut word = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&' ') => {
                chars.next();
                word.push(' ');
            }
            '\\' if !windows || chars.peek().is_none() => return None,
            '\\' if chars.peek() == Some(&':') => {
                // An escaped drive colon is validated on the next iteration.
            }
            ':' => {
                if !windows
                    || word.len() != 1
                    || !word.as_bytes()[0].is_ascii_alphabetic()
                    || !matches!(chars.peek(), Some('/' | '\\'))
                {
                    return None;
                }
                word.push(':');
            }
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
    fn windows_depfiles_preserve_drives_shares_and_spaces() {
        let target = r"C:\build dir\app.exe";
        let rule = "C\\:/build\\ dir/app.exe: C:\\Program\\ Files\\sdk.h \\\r\n D\\:/src/main.rs \\\\server\\share\\file.h\r\n";
        assert_eq!(
            parse_dependencies(rule, target, true),
            Some(vec![
                r"C:\Program Files\sdk.h".into(),
                "D:/src/main.rs".into(),
                r"\\server\share\file.h".into()
            ])
        );
        assert!(parse_dependencies(r"anvix: C:\file", "anvix", false).is_none());
        for line in [
            r"anvix: C:relative",
            r"anvix: file:stream",
            r"anvix: 1:/bad",
            r"anvix: a b: c",
        ] {
            assert!(parse_dependencies(line, "anvix", true).is_none());
        }
    }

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
