//! Daemon-local freshness guards. Drain the kernel queue synchronously under
//! the build lock, before looking up any work from an earlier request.
use super::*;
use inotify::{EventMask, Inotify, WatchMask};
use std::{
    cell::RefCell,
    io,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

static EPOCH: AtomicU64 = AtomicU64::new(0);
static STRUCTURE: AtomicU64 = AtomicU64::new(0);

pub fn epoch() -> Option<u64> {
    let n = EPOCH.load(Relaxed);
    (n != 0).then_some(n)
}
pub fn structure() -> Option<u64> {
    epoch().map(|_| STRUCTURE.load(Relaxed))
}

#[derive(Default)]
pub struct Workspace {
    queue: Option<Inotify>,
    generation: u64,
}

fn watch_tree(queue: &Inotify, dir: &Path) -> io::Result<()> {
    queue.watches().add(
        dir,
        WatchMask::ATTRIB
            | WatchMask::CREATE
            | WatchMask::DELETE
            | WatchMask::MOVE
            | WatchMask::MODIFY
            | WatchMask::CLOSE_WRITE
            | WatchMask::DELETE_SELF
            | WatchMask::MOVE_SELF
            | WatchMask::DONT_FOLLOW
            | WatchMask::ONLYDIR,
    )?;
    for item in fs::read_dir(dir)? {
        let item = item?;
        if item.file_type()?.is_dir() && !files::ignored(&item.path()) {
            watch_tree(queue, &item.path())?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Changes {
    data: bool,
    structure: bool,
}

fn drain(queue: &mut Inotify) -> io::Result<Changes> {
    let mut changes = Changes::default();
    let mut buf = [0u8; 16384];
    loop {
        match queue.read_events(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(changes),
            Err(e) => return Err(e),
            Ok(events) => {
                for event in events {
                    let Some(name) = event.name else {
                        // Includes queue overflow, unmount and lost watches.
                        return Err(io::Error::other("watch invalidated"));
                    };
                    if files::ignored(Path::new(name)) {
                        continue;
                    }
                    changes.data = true;
                    if event.mask.intersects(
                        EventMask::CREATE
                            | EventMask::DELETE
                            | EventMask::MOVED_FROM
                            | EventMask::MOVED_TO,
                    ) {
                        if event.mask.contains(EventMask::ISDIR) {
                            return Err(io::Error::other("directory tree changed"));
                        }
                        changes.structure = true;
                    }
                }
            }
        }
    }
}

impl Workspace {
    pub fn same_layout(&mut self) -> bool {
        if env::var_os("ANVIX_REHASH").is_some() {
            return false;
        }
        let mut layout = false;
        if let Some(q) = self.queue.as_mut()
            && let Ok(changes) = drain(q)
        {
            if !changes.data {
                return true;
            }
            layout = !changes.structure;
            if changes.structure {
                STRUCTURE.fetch_add(1, Relaxed);
            }
        } else {
            self.queue = Inotify::init()
                .and_then(|q| {
                    watch_tree(&q, Path::new("."))?;
                    Ok(q)
                })
                .ok();
            STRUCTURE.fetch_add(1, Relaxed);
        }
        self.generation += 1;
        EPOCH.store(
            if self.queue.is_some() {
                self.generation
            } else {
                0
            },
            Relaxed,
        );
        layout
    }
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
        self.0.insert(path.to_owned(), stat(path).ok()?);
        Some(())
    }
    pub fn file(&mut self, path: &Path) -> Option<()> {
        let m = path.metadata().ok()?;
        if !m.is_file() || fingerprint::recent(&m) {
            return None;
        }
        self.0.insert(path.to_owned(), Some(fingerprint::stamp(&m)));
        Some(())
    }
    pub fn valid(&self) -> bool {
        self.0
            .iter()
            .all(|(p, s)| stat(p).is_ok_and(|now| now == *s))
    }
}

thread_local! { static ANALYSIS: RefCell<Option<Snapshot>> = const {RefCell::new(None)}; }
pub fn start_analysis() {
    ANALYSIS.set(epoch().map(|_| Snapshot::default()));
}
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

    #[test]
    fn lost_directory_watch_requires_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let mut queue = Inotify::init().unwrap();
        watch_tree(&queue, tmp.path()).unwrap();
        assert!(!drain(&mut queue).unwrap().data);
        let file = tmp.path().join("file");
        fs::write(&file, "first").unwrap();
        assert!(drain(&mut queue).unwrap().structure);
        fs::write(file, "second").unwrap();
        let changes = drain(&mut queue).unwrap();
        assert!(changes.data && !changes.structure);
        tmp.close().unwrap();
        assert!(drain(&mut queue).is_err());
    }
}
