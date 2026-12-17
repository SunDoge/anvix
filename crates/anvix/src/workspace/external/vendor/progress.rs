//! Publish immutable bundles before atomically replacing the workspace manifest.
use super::*;

const ROOT: &str = "vendor-lock";
const MANIFEST: &str = "vendor-lock/manifest.json";
type Revisions = BTreeMap<String, git::Revision>;

fn read() -> Result<Revisions> {
    let path = Path::new(MANIFEST);
    ensure!(
        !Path::new(ROOT).is_symlink() && !path.is_symlink(),
        "refusing symlinked vendor lock"
    );
    if !path.try_exists()? {
        return Ok(Revisions::new());
    }
    serde_json::from_slice(&fs::read(path)?).context("invalid vendor manifest")
}

fn base(name: &str, repo: &git::Repository) -> Result<String> {
    if let Some(commit) = &repo.commit {
        return Ok(commit.to_ascii_lowercase());
    }
    Ok(lock::source(name, repo)?
        .context("missing vendor pin in anvix.lock")?
        .commit)
}

fn active(source: &Source, dir: &Path) -> bool {
    source
        .local
        .as_ref()
        .is_some_and(|p| dir.canonicalize().is_ok_and(|d| d == *p))
}

impl Config {
    fn vendor_repo(&self, name: &str) -> Result<&git::Repository> {
        let source = self.source(name)?;
        ensure!(
            !name.eq_ignore_ascii_case(".git") && source.patches.is_empty(),
            "expected an unpatched Git source"
        );
        let Origin::Git(repo) = &source.source else {
            bail!("vendor requires a Git source")
        };
        Ok(repo)
    }

    pub(super) fn vendor_status(&self, only: Option<&str>) -> Result<()> {
        let saved = read()?;
        let names = match only {
            Some(name) => BTreeSet::from([name]),
            None => self
                .sources
                .keys()
                .filter(|n| directory(n).exists())
                .chain(saved.keys())
                .map(String::as_str)
                .collect(),
        };
        for name in names {
            let repo = self.vendor_repo(name)?;
            let dir = directory(name);
            let stored = saved.get(name).map_or("-", |r| r.head.as_str());
            if !dir.try_exists()? {
                println!("{name} missing saved={stored}");
                continue;
            }
            let state = if active(self.source(name)?, &dir) {
                "active"
            } else {
                "inactive"
            };
            let head = repo.vendor_head(&dir)?;
            println!(
                "{name} {state} {} HEAD={head} saved={stored}\n{}",
                dir.display(),
                repo.vendor_status(&dir)?
            );
        }
        Ok(())
    }

    pub(super) fn vendor_save(&self, only: Option<&str>) -> Result<()> {
        let mut saved = read()?;
        let names: Vec<_> = match only {
            Some(name) => vec![name],
            None => self
                .sources
                .values()
                .filter(|s| active(s, &directory(&s.name)))
                .map(|s| s.name.as_str())
                .collect(),
        };
        ensure!(!names.is_empty(), "no active vendor checkouts");
        let stage = tempfile::tempdir_in(".")?;
        for name in &names {
            let repo = self.vendor_repo(name)?;
            let dir = directory(name);
            ensure!(
                active(self.source(name)?, &dir),
                "run anvix vendor edit {name} first"
            );
            let rev = repo
                .vendor_save(&dir, base(name, repo)?, stage.path())
                .with_context(|| format!("saving {name}"))?;
            saved.insert(name.to_string(), rev);
        }
        fs::create_dir_all(ROOT)?;
        for file in fs::read_dir(stage.path())? {
            let file = file?;
            let dest = Path::new(ROOT).join(file.file_name());
            ensure!(!dest.is_symlink(), "refusing symlinked vendor bundle");
            fs::rename(file.path(), dest)?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(ROOT)?;
        serde_json::to_writer_pretty(&mut tmp, &saved)?;
        tmp.persist(MANIFEST)?;
        for name in names {
            println!("{name} saved {}", saved[name].head);
        }
        Ok(())
    }

    pub(super) fn vendor_restore(&self, only: Option<&str>) -> Result<()> {
        let saved = read()?;
        ensure!(!saved.is_empty(), "no saved vendor revisions");
        let names: Vec<_> = match only {
            Some(name) => vec![name],
            None => saved.keys().map(String::as_str).collect(),
        };
        for name in names {
            let rev = saved
                .get(name)
                .with_context(|| format!("no saved revision for {name}"))?;
            let repo = self.vendor_repo(name)?;
            let dir = directory(name);
            ensure!(!dir.is_symlink(), "refusing symlinked vendor checkout");
            if let Some(local) = &self.source(name)?.local {
                ensure!(
                    *local == env::current_dir()?.join(&dir),
                    "another local override is active for {name}"
                );
            }
            repo.vendor_restore(&dir, &base(name, repo)?, rev, Path::new(ROOT))
                .with_context(|| format!("restoring {name}"))?;
            self.enable_vendor(name, &dir)?;
        }
        Ok(())
    }
}
