//! Connect editable Git checkouts to the ordinary external-source override path.
use super::*;
mod progress;
mod publish;
use crate::cli::RepoCommand;

fn directory(name: &str) -> PathBuf {
    Path::new("repos").join(name)
}

impl Config {
    pub fn repo(&self, command: RepoCommand) -> Result<()> {
        use RepoCommand::*;
        ensure!(
            !Path::new("repos").is_symlink(),
            "refusing symlinked repo directory"
        );
        if !matches!(command, Status { .. }) {
            ensure!(
                env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
                "repo changes forbidden in locked mode"
            );
        }
        let name = match &command {
            Status { name, fetch } => return self.repo_status(name.as_deref(), *fetch),
            Pin {
                name,
                cargo_package,
            } => return self.repo_pin(name.as_deref(), cargo_package.as_deref()),
            Publish { dry_run } => return self.repo_publish(*dry_run),
            Save { name } => return self.repo_save(name.as_deref()),
            Restore { name } => return self.repo_restore(name.as_deref()),
            Edit { name, .. } | Push { name, .. } | Update { name } => name.as_str(),
        };
        let source = self.source(name)?;
        ensure!(
            !name.eq_ignore_ascii_case(".git"),
            "reserved repo directory"
        );
        let Origin::Git(repo) = &source.source else {
            bail!("repo requires a Git source")
        };
        let dir = directory(name);
        ensure!(
            source.patches.is_empty(),
            "repo does not apply a patch stack; use a separate checkout and anvix patch"
        );
        if let Some(local) = &source.local {
            ensure!(
                dir.try_exists()? && *local == platform::canonicalize(&dir)?,
                "another local override is active for {name}"
            );
        }
        match command {
            Edit { ref branch, .. } => {
                if dir.try_exists()? {
                    repo.repo_verify(&dir)?;
                    ensure!(branch.is_none(), "use git switch in the existing checkout");
                } else {
                    ensure!(!dir.is_symlink(), "refusing symlinked repository checkout");
                    let mut new_pin = None;
                    let commit = if let Some(commit) = &repo.commit {
                        commit.clone()
                    } else if let Some(pin) = lock::source(name, repo)? {
                        pin.commit
                    } else {
                        new_pin.insert(repo.resolve()?).commit.clone()
                    };
                    repo.repo_create(&dir, &commit, branch.as_deref())?;
                    if let Some(pin) = new_pin {
                        lock::save_sources(BTreeMap::from([(name.into(), pin)]), false)?;
                    }
                }
                self.enable_repo(name, &dir)
            }
            Push { dry_run, .. } => {
                println!("{}", repo.repo_push(&dir, dry_run)?);
                Ok(())
            }
            Update { .. } => {
                ensure!(source.local.is_some(), "run anvix repo edit {name} first");
                let pin = repo.repo_update(&dir)?;
                lock::save_sources(BTreeMap::from([(name.into(), pin)]), false)?;
                self.fetch(Some(name))
            }
            Pin { .. } | Publish { .. } | Status { .. } | Save { .. } | Restore { .. } => {
                unreachable!()
            }
        }
    }
    fn enable_repo(&self, name: &str, dir: &Path) -> Result<()> {
        let tree = git::local_snapshot(dir, Path::new(".anvix/external/trees"), hash)?;
        self.set_override(Some(name), Some(dir), false)?;
        expose(name, &tree)?;
        println!("{name} {}", dir.display());
        Ok(())
    }
}
