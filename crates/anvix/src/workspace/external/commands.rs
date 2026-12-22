//! Workspace-local overrides and explicit maintenance commands.
use super::*;

const OVERRIDES: &str = ".anvix/overrides.json";
fn overrides() -> Result<BTreeMap<String, PathBuf>> {
    let path = Path::new(OVERRIDES);
    incremental::track(|s| s.add(path));
    ensure!(!path.is_symlink(), "refusing symlinked {OVERRIDES}");
    if !path.try_exists()? {
        return Ok(BTreeMap::new());
    }
    serde_json::from_slice(&fs::read(path)?).context("invalid local overrides")
}

impl Config {
    pub(in crate::workspace) fn load_overrides(&mut self) -> Result<()> {
        for (name, path) in overrides()? {
            if let Some(source) = self.sources.get_mut(&name) {
                source.local = Some(path);
            }
        }
        Ok(())
    }

    pub fn set_override(&self, name: Option<&str>, dir: Option<&Path>, remove: bool) -> Result<()> {
        let mut entries = overrides()?;
        match (name, dir, remove) {
            (None, None, false) => {
                for (name, path) in entries {
                    println!("{name} {}", path.display());
                }
                return Ok(());
            }
            (Some(name), None, true) => {
                ensure!(
                    entries.remove(name).is_some(),
                    "no local override for {name}"
                );
            }
            (Some(name), Some(path), false) => {
                self.source(name)?;
                let path = platform::canonicalize(path)?;
                ensure!(
                    path.is_dir() && !path.starts_with(env::current_dir()?.join(".anvix")),
                    "expected a source directory outside .anvix"
                );
                entries.insert(name.into(), path);
            }
            _ => bail!("use anvix override [NAME DIRECTORY] or anvix override --remove NAME"),
        }
        let mut tmp = tempfile::NamedTempFile::new_in(".anvix")?;
        serde_json::to_writer_pretty(&mut tmp, &entries)?;
        tmp.persist(OVERRIDES)?;
        Ok(())
    }

    pub fn update(&self, name: Option<&str>) -> Result<()> {
        let sources = match name {
            Some(n) => vec![self.source(n)?],
            None => self.sources.values().collect(),
        };
        let mut pins = BTreeMap::new();
        let mut trees = BTreeMap::new();
        for source in sources {
            let Origin::Git(repo) = &source.source else {
                ensure!(name.is_none(), "{} is not a Git source", source.name);
                continue;
            };
            if repo.commit.is_some() {
                ensure!(name.is_none(), "{} uses a fixed commit", source.name);
                continue;
            }
            ensure!(
                source.local.is_none(),
                "remove the local override for {} before updating",
                source.name
            );
            lock::source(&source.name, repo)?;
            ensure!(
                env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
                "cannot update anvix.lock in locked mode"
            );
            let pin = repo.resolve()?;
            let tree = source.prepare_origin(&Origin::Git(repo.pinned(&pin)?), true)?;
            trees.insert(source.name.clone(), tree);
            pins.insert(source.name.clone(), pin);
        }
        if !pins.is_empty() || name.is_none() {
            lock::save_sources(pins.clone(), name.is_none())?;
            for (source, tree) in trees {
                expose(&source, &tree)?;
            }
            for (name, pin) in pins {
                println!("{name} {}", pin.commit);
            }
        }
        Ok(())
    }

    pub fn patch(&self, name: &str, dir: &Path, out: &Path, refresh: bool) -> Result<()> {
        let source = self.source(name)?;
        let Origin::Git(repo) = &source.source else {
            bail!("patch requires a Git source")
        };
        let repo = if repo.commit.is_none() {
            repo.pinned(
                &lock::source(name, repo)?.context("fetch the source before generating a patch")?,
            )?
        } else {
            repo.clone()
        };
        safe(out.to_str().context("invalid output path")?)?;
        ensure!(
            out.extension().is_some_and(|e| e == "patch" || e == "diff"),
            "expected .patch or .diff output"
        );
        ensure!(!out.is_symlink(), "refusing symlinked patch");
        let position = source.patches.iter().position(|p| Path::new(p) == out);
        if refresh {
            ensure!(
                out.is_file() && position.is_some(),
                "--refresh requires an existing declared patch"
            );
        } else {
            ensure!(!out.try_exists()?, "patch already exists; use --refresh");
        }
        let position = position.unwrap_or(source.patches.len());
        let patch = repo.staged_patch(dir, &source.patches[..position])?;
        let parent = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        ensure!(
            platform::canonicalize(parent)?.starts_with(env::current_dir()?),
            "patch must be inside the workspace"
        );
        let temp = tempfile::NamedTempFile::new_in(parent)?;
        fs::write(temp.path(), patch)?;
        let mut check = source.clone();
        let file = temp
            .path()
            .to_str()
            .context("invalid patch path")?
            .to_owned();
        if position < check.patches.len() {
            check.patches[position] = file;
        } else {
            check.patches.push(file);
        }
        check.prepare_origin(&Origin::Git(repo), true)?;
        if refresh {
            temp.persist(out)?;
        } else {
            temp.persist_noclobber(out)?;
        }
        println!("{}", out.display());
        Ok(())
    }
}
