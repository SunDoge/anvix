use crate::{parallel, patterns::Patterns};
use anyhow::{Context as _, Result, ensure};
use std::{
    fs,
    path::{Component, Path},
};

pub fn safe(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && Path::new(s)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "expected project-relative path: {s}"
    );
    Ok(())
}

// Case-insensitive volumes can match the legacy Cargo build.ts as BUILD.ts.
pub fn has_ts_graph(dir: &Path) -> bool {
    if !dir.join("BUILD.ts").is_file() {
        return false;
    }
    if cfg!(any(windows, target_os = "macos")) && dir.join("build.ts").is_file() {
        return dir
            .read_dir()
            .is_ok_and(|entries| entries.flatten().any(|e| e.file_name() == "BUILD.ts"));
    }
    true
}

pub fn has_graph(dir: &Path) -> bool {
    dir.join("BUILD.tyl").is_file() || has_ts_graph(dir)
}

pub fn ignored(path: &Path) -> bool {
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                ".git"
                    | ".venv"
                    | ".zig-cache"
                    | "zig-out"
                    | ".dart_tool"
                    | ".gradle"
                    | "__pycache__"
                    | ".pytest_cache"
                    | ".anvix"
                    | "target"
                    | "node_modules"
            )
        )
    })
}

// Walk real directories only. A glob is local to a package, even for **.
pub fn glob(pkg: &Path, include: Vec<String>, exclude: Vec<String>) -> Result<Vec<String>> {
    expand(pkg, include, exclude, true)
}

pub fn external_glob(
    root: &Path,
    include: Vec<String>,
    exclude: Vec<String>,
) -> Result<Vec<String>> {
    expand(root, include, exclude, false)
}

fn expand(
    pkg: &Path,
    include: Vec<String>,
    exclude: Vec<String>,
    local: bool,
) -> Result<Vec<String>> {
    let root = Path::new(".").join(pkg);
    let search = Search {
        root: &root,
        include: Patterns::paths(&include)?,
        exclude: Patterns::paths(&exclude)?,
        local,
    };
    let mut files = Vec::new();
    search.visit(&root, &mut files)?;
    files.sort();
    Ok(files)
}

struct Search<'a> {
    root: &'a Path,
    include: Patterns,
    exclude: Patterns,
    local: bool,
}

fn boundary(dir: &Path) -> bool {
    has_graph(dir) || dir.join(".anvixroot").exists()
}

impl Search<'_> {
    fn add(&self, path: &Path, out: &mut Vec<String>) -> Result<()> {
        let rel = path.strip_prefix(self.root)?;
        if self.include.matches(rel) && !self.exclude.matches(rel) {
            out.push(
                rel.to_str()
                    .context("non-UTF8 source path")?
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
        Ok(())
    }

    fn visit(&self, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        let start = out.len();
        let mut dirs = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if self.local && ignored(Path::new(&entry.file_name())) {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                dirs.push(entry.path());
                // jwalk waits on Rayon, so never start it from a pool worker.
                if dirs.len() == 48
                    && parallel::jobs() > 1
                    && rayon::current_thread_index().is_none()
                {
                    parallel::start()?;
                    out.truncate(start);
                    return self.walk(dir, out);
                }
            } else if ty.is_file() {
                self.add(&entry.path(), out)?;
            }
        }
        for child in dirs {
            if !self.local || !boundary(&child) {
                self.visit(&child, out)?;
            }
        }
        Ok(())
    }

    fn walk(&self, dir: &Path, out: &mut Vec<String>) -> Result<()> {
        let local = self.local;
        let entries = jwalk::WalkDir::new(dir)
            .skip_hidden(false)
            .follow_links(false)
            .process_read_dir(move |depth, _, _, children| {
                if local && depth.is_some() {
                    children.retain(|child| match child {
                        Err(_) => true,
                        Ok(e) => {
                            !ignored(Path::new(e.file_name()))
                                && (!e.file_type().is_dir() || !boundary(&e.path()))
                        }
                    });
                }
            });
        for entry in entries {
            let e = entry?;
            if let Some(err) = e
                .read_children
                .as_ref()
                .and_then(|children| children.error())
            {
                anyhow::bail!("{err}");
            }
            if e.file_type().is_file() {
                self.add(&e.path(), out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn parallel_walk_reports_unreadable_children() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let blocked = tmp.path().join("blocked");
        fs::create_dir(&blocked)?;
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000))?;
        // Privileged test runners can read directories regardless of their mode.
        if fs::read_dir(&blocked).is_err() {
            let search = Search {
                root: tmp.path(),
                include: Patterns::paths(&["**/*.rs".into()])?,
                exclude: Patterns::paths(&[])?,
                local: false,
            };
            let err = search.walk(tmp.path(), &mut vec![]).unwrap_err();
            assert!(err.to_string().contains("blocked"), "{err}");
        }
        Ok(())
    }

    #[test]
    fn parallel_walk_preserves_boundaries_hidden_paths_and_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in [".hidden", "src", "child", "other", "target", "node_modules"] {
            let p = root.join(dir);
            fs::create_dir(&p).unwrap();
            fs::write(p.join("a.rs"), "").unwrap();
        }
        fs::write(root.join("BUILD.ts"), "").unwrap();
        fs::write(root.join("child/BUILD.ts"), "").unwrap();
        fs::write(root.join("other/.anvixroot"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("src"), root.join("linked")).unwrap();
        for local in [true, false] {
            let search = Search {
                root,
                include: Patterns::paths(&["**/*.rs".into(), ".hidden/*".into()]).unwrap(),
                exclude: Patterns::paths(&[]).unwrap(),
                local,
            };
            let mut serial = vec![];
            let mut parallel = vec![];
            search.visit(root, &mut serial).unwrap();
            search.walk(root, &mut parallel).unwrap();
            serial.sort();
            parallel.sort();
            assert_eq!(parallel, serial);
            assert!(parallel.iter().any(|path| path == "src/a.rs"));
            assert_eq!(parallel.len(), if local { 2 } else { 6 });
        }
    }
}
