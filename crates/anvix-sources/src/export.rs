use super::*;
use anvix_platform as platform;
use std::collections::BTreeSet;

fn copy_file(src: &Path, dst: &Path) -> Result<()> {
    let input = fs::File::open(src)?;
    let output = fs::File::create_new(dst)?;
    platform::copy_data(&input, &output, true)?;
    platform::set_mode(&output, platform::mode(&input.metadata()?))?;
    Ok(())
}

pub fn export_files(src: &Path, dest: &Path) -> Result<()> {
    copy_tree(src, dest, false)
}

pub(super) fn copy_tree(src: &Path, dest: &Path, links: bool) -> Result<()> {
    fn visit(
        root: &Path,
        src: &Path,
        dest: &Path,
        links: bool,
        active: &mut BTreeSet<PathBuf>,
    ) -> Result<()> {
        ensure!(
            active.insert(src.to_owned()),
            "cyclic Git link {}",
            src.display()
        );
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            if entry.file_name() == ".git" {
                continue;
            }
            let path = dest.join(entry.file_name());
            let mut file = entry.path();
            if entry.file_type()?.is_symlink() {
                ensure!(links, "unsupported Git link: {}", path.display());
                ensure!(fs::read_link(&file)?.is_relative(), "absolute Git link");
                file = file.canonicalize()?;
                ensure!(
                    file.strip_prefix(root).is_ok_and(|rel| !rel
                        .components()
                        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))),
                    "Git link escapes source"
                );
            }
            if file.is_dir() {
                fs::create_dir(&path)?;
                visit(root, &file, &path, links, active)?;
            } else {
                ensure!(file.is_file(), "unsupported Git file {}", file.display());
                copy_file(&file, &path)?;
            }
        }
        active.remove(src);
        Ok(())
    }
    let root = src.canonicalize()?;
    visit(&root, &root, dest, links, &mut BTreeSet::new())
}

// Do not publish links to a mutable development checkout. Snapshot tracked
// and non-ignored files, including unstaged edits, without copying .git.
pub fn local_snapshot(
    dir: &Path,
    base: &Path,
    hash: impl Fn(&Path) -> Result<String>,
) -> Result<String> {
    let root = dir
        .canonicalize()
        .with_context(|| format!("reading override {}", dir.display()))?;
    ensure!(root.is_dir(), "override requires a directory");
    let mut files = BTreeSet::new();
    if root.join(".git").exists() {
        let list = git(
            &root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        for item in list.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let rel = Path::new(std::str::from_utf8(item)?);
            ensure!(
                rel.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
                "invalid Git path"
            );
            if !rel.starts_with(".anvix") {
                files.insert(rel.to_owned());
            }
        }
    } else {
        fn scan(dir: &Path, root: &Path, files: &mut BTreeSet<PathBuf>) -> Result<()> {
            for ent in fs::read_dir(dir)? {
                let ent = ent?;
                if matches!(
                    ent.file_name().to_str(),
                    Some(".anvix" | ".git" | "node_modules" | "target" | ".venv")
                ) {
                    continue;
                }
                if ent.file_type()?.is_dir() {
                    scan(&ent.path(), root, files)?
                } else {
                    files.insert(ent.path().strip_prefix(root)?.to_owned());
                }
            }
            Ok(())
        }
        scan(&root, &root, &mut files)?;
    }
    fs::create_dir_all(base)?;
    let mut manifest = Vec::new();
    let mut digest = blake3::Hasher::new();
    for rel in files {
        let input = root.join(&rel);
        if !input.try_exists()? && !input.is_symlink() {
            continue;
        }
        ensure!(
            input.is_file() && input.canonicalize()? == input,
            "unsupported override link or submodule {}",
            input.display()
        );
        let record = (rel, platform::mode(&input.metadata()?), hash(&input)?);
        digest.update(&serde_json::to_vec(&record)?);
        manifest.push(record);
    }
    let dest = base.join(format!("local-{}", digest.finalize()));
    if !dest.is_dir() {
        let tmp = tempfile::tempdir_in(base)?;
        for (rel, mode, expected) in manifest {
            let file = tmp.path().join(&rel);
            fs::create_dir_all(file.parent().unwrap())?;
            copy_file(&root.join(&rel), &file)?;
            ensure!(
                platform::mode(&file.metadata()?) == mode && hash(&file)? == expected,
                "local source changed while copying {}",
                rel.display()
            );
        }
        fs::rename(tmp.path(), &dest)?;
    }
    Ok(dest
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/"))
}
