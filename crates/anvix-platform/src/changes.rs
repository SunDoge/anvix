//! Daemon-local freshness guards. Drain the kernel queue synchronously under
//! the build lock, before looking up any work from an earlier request.
use inotify::{EventMask, Inotify, WatchMask};
use std::{env, fs, path::Path};
use std::{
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

fn watch_tree(queue: &Inotify, dir: &Path, ignored: fn(&Path) -> bool) -> io::Result<()> {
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
        if item.file_type()?.is_dir() && !ignored(&item.path()) {
            watch_tree(queue, &item.path(), ignored)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Changes {
    data: bool,
    structure: bool,
}

fn drain(queue: &mut Inotify, ignored: fn(&Path) -> bool) -> io::Result<Changes> {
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
                    if ignored(Path::new(name)) {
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
    pub fn same_layout(&mut self, ignored: fn(&Path) -> bool) -> bool {
        if env::var_os("ANVIX_REHASH").is_some() {
            return false;
        }
        let mut layout = false;
        if let Some(q) = self.queue.as_mut()
            && let Ok(changes) = drain(q, ignored)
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
                    watch_tree(&q, Path::new("."), ignored)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_directory_watch_requires_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let mut queue = Inotify::init().unwrap();
        watch_tree(&queue, tmp.path(), |_| false).unwrap();
        assert!(!drain(&mut queue, |_| false).unwrap().data);
        let file = tmp.path().join("file");
        fs::write(&file, "first").unwrap();
        assert!(drain(&mut queue, |_| false).unwrap().structure);
        fs::write(file, "second").unwrap();
        let changes = drain(&mut queue, |_| false).unwrap();
        assert!(changes.data && !changes.structure);
        tmp.close().unwrap();
        assert!(drain(&mut queue, |_| false).is_err());
    }
}
