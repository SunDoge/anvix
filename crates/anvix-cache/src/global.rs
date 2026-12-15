//! One user-wide blob store, with action results scoped to a Git repository.
//! Worktrees materialize private files. Only immutable bytes leave the workspace.
use super::{Manifest, blob, index, key, restore, write_index};
use anyhow::{Context, Result, ensure};
use memchr::memmem;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock},
};

pub(super) struct Store {
    pub root: PathBuf,
    actions: PathBuf,
    private: PathBuf,
    workspace: PathBuf,
}
pub(super) static STORE: LazyLock<Option<Store>> = LazyLock::new(|| match Store::open() {
    Ok(store) => store,
    Err(err) => {
        eprintln!("warning: using workspace-only cache: {err:#}");
        None
    }
});

fn git_scope(workspace: &Path) -> Option<String> {
    // Don't spawn Git in standalone projects. Resolve linked worktrees and
    // separate Git directories through Git itself, including relative gitfiles.
    if !workspace.ancestors().any(|p| p.join(".git").exists()) {
        return None;
    }
    let output = Command::new("git")
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-prefix",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(blake3::hash(&output.stdout).to_string())
}

pub(super) fn root() -> Result<PathBuf> {
    let configured = env::var_os("ANVIX_CACHE_DIR").map(PathBuf::from);
    ensure!(
        configured.as_deref() != Some(Path::new("off")),
        "global cache is disabled"
    );
    let workspace = env::current_dir()?;
    let base = configured
        .or_else(|| {
            env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| {
                    if cfg!(windows) {
                        env::var_os("LOCALAPPDATA").map(PathBuf::from)
                    } else {
                        env::home_dir().map(|p| p.join(".cache"))
                    }
                })
                .map(|p| p.join("anvix"))
        })
        .context("no user cache directory")?;
    ensure!(base.is_absolute(), "ANVIX_CACHE_DIR must be absolute");
    let root = base.join("build-v1");
    ensure!(
        !root.starts_with(workspace.join(".anvix")),
        "shared cache must be outside .anvix"
    );
    Ok(root)
}

impl Store {
    fn open() -> Result<Option<Self>> {
        let workspace = env::current_dir()?;
        let configured = env::var_os("ANVIX_CACHE_DIR").map(PathBuf::from);
        if configured.as_deref() == Some(Path::new("off")) {
            return Ok(None);
        }
        let scope = env::var("ANVIX_CACHE_NAMESPACE")
            .ok()
            .filter(|s| !s.is_empty())
            .map(|s| format!("explicit:{s}"))
            .or_else(|| git_scope(&workspace))
            .or_else(|| configured.as_ref().map(|_| "standalone".to_owned()));
        let Some(scope) = scope else { return Ok(None) };
        let root = root()?;
        let namespace = key(
            "worktree-v1",
            (
                scope,
                env::consts::OS,
                env::consts::ARCH,
                env::var_os("ANVIX_CACHE_SALT")
                    .as_deref()
                    .map(|s| s.as_encoded_bytes()),
            ),
        )?;
        let private = root.join("actions").join(key(
            "private-refs-v1",
            (&namespace, workspace.as_os_str().as_encoded_bytes()),
        )?);
        let actions = root.join("actions").join(namespace);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&actions)?;
        builder.create(root.join("cas/blake3"))?;
        tempfile::NamedTempFile::new_in(&actions)?;
        Ok(Some(Self {
            root,
            actions,
            private,
            workspace,
        }))
    }

    pub fn action(&self, id: &str) -> Action<'_> {
        Action {
            store: self,
            private: self
                .private
                .join(&id[..2])
                .join(id)
                .with_extension("postcard"),
            path: self
                .actions
                .join(&id[..2])
                .join(id)
                .with_extension("postcard"),
        }
    }
}

pub(super) struct Action<'a> {
    store: &'a Store,
    path: PathBuf,
    private: PathBuf,
}
impl Action<'_> {
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    pub fn reused(&self) -> bool {
        super::maintenance::touch(&self.path) || super::maintenance::touch(&self.private)
    }

    // Lock the recipe, never the whole cache. A waiting process rechecks
    // the manifest after the producer publishes it or exits unexpectedly.
    pub fn lock(&self) -> Result<fs::File> {
        fs::create_dir_all(self.path.parent().unwrap())?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    pub fn seed(&self, dir: &Path, id: &str, entries: &Manifest) -> Result<()> {
        let _guard = self.lock()?;
        if !self.exists() {
            super::store(dir, entries)?;
            self.publish(id, entries)?;
        }
        Ok(())
    }

    pub fn materialize(&self, dir: &Path, id: &str, name: &str) -> Result<Arc<Manifest>> {
        let expected = index::local(id, &fs::read(&self.path)?)?;
        ensure!(
            expected.contains_key(Path::new(name)),
            "missing action output"
        );
        restore(dir, &expected, &Manifest::new())?;
        self.reused();
        Ok(expected)
    }

    pub fn publish(&self, id: &str, entries: &Manifest) -> Result<()> {
        // Tools sometimes embed the absolute build directory in generated
        // configs, debug info or loader search paths. Never rewrite binaries.
        let needle = self.store.workspace.as_os_str().as_encoded_bytes();
        let finder = memmem::Finder::new(needle);
        let mut buf = vec![0; 128 * 1024 + needle.len()];
        for entry in entries.values() {
            if contains_path(fs::File::open(blob(entry))?, &finder, &mut buf)? {
                // Keep the CAS references alive for local recovery. This
                // manifest is never considered by cross-worktree lookup.
                fs::create_dir_all(self.private.parent().unwrap())?;
                write_index(&self.private, id, entries)?;
                tracing::debug!(target:"anvix::cache",key=id,"skipped sharing output containing the workspace path");
                return Ok(());
            }
        }
        write_index(&self.path, id, entries)
    }
}

fn contains_path(
    mut input: impl Read,
    finder: &memmem::Finder<'_>,
    buf: &mut [u8],
) -> Result<bool> {
    let mut carry = 0;
    loop {
        let n = input.read(&mut buf[carry..])?;
        if n == 0 {
            return Ok(false);
        }
        let used = n + carry;
        if finder.find(&buf[..used]).is_some() {
            return Ok(true);
        }
        carry = used.min(finder.needle().len() - 1);
        buf.copy_within(used - carry..used, 0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_split_across_reads() {
        let finder = memchr::memmem::Finder::new(b"/path");
        let mut buf = [0; 8];
        assert!(super::contains_path(&b"binary/path/data"[..], &finder, &mut buf).unwrap());
        assert!(!super::contains_path(&b"binary/pat/data"[..], &finder, &mut buf).unwrap());
    }
}
