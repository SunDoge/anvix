//! Connect editable Git checkouts to the ordinary external-source override path.
use super::*;
use crate::cli::VendorCommand;

fn directory(name: &str) -> PathBuf {
    Path::new("vendor").join(name)
}

impl Config {
    pub fn vendor(&self, command: VendorCommand) -> Result<()> {
        use VendorCommand::*;
        ensure!(
            !Path::new("vendor").is_symlink(),
            "refusing symlinked vendor directory"
        );
        let name = match &command {
            Status { name: None } => {
                for name in self.sources.keys().filter(|n| directory(n).exists()) {
                    self.vendor(Status {
                        name: Some(name.clone()),
                    })?;
                }
                return Ok(());
            }
            Status { name: Some(n) }
            | Edit { name: n, .. }
            | Push { name: n, .. }
            | Update { name: n } => n.as_str(),
        };
        let source = self.source(name)?;
        ensure!(
            !name.eq_ignore_ascii_case(".git"),
            "reserved vendor directory"
        );
        let Origin::Git(repo) = &source.source else {
            bail!("vendor requires a Git source")
        };
        let dir = directory(name);
        if let Status { .. } = command {
            let state = if source.local.as_ref() == Some(&dir.canonicalize()?) {
                "active"
            } else {
                "inactive"
            };
            println!(
                "{name} {state} {}\n{}",
                dir.display(),
                repo.vendor_status(&dir)?
            );
            return Ok(());
        }
        ensure!(
            env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
            "vendor changes forbidden in locked mode"
        );
        ensure!(
            source.patches.is_empty(),
            "vendor does not apply a patch stack; use a separate checkout and anvix patch"
        );
        if let Some(local) = &source.local {
            ensure!(
                dir.try_exists()? && *local == dir.canonicalize()?,
                "another local override is active for {name}"
            );
        }
        match command {
            Edit { ref branch, .. } => {
                if dir.try_exists()? {
                    repo.vendor_verify(&dir)?;
                    ensure!(branch.is_none(), "use git switch in the existing checkout");
                } else {
                    ensure!(!dir.is_symlink(), "refusing symlinked vendor checkout");
                    let mut new_pin = None;
                    let commit = if let Some(commit) = &repo.commit {
                        commit.clone()
                    } else if let Some(pin) = lock::source(name, repo)? {
                        pin.commit
                    } else {
                        new_pin.insert(repo.resolve()?).commit.clone()
                    };
                    repo.vendor_create(&dir, &commit, branch.as_deref())?;
                    if let Some(pin) = new_pin {
                        lock::save_sources(BTreeMap::from([(name.into(), pin)]), false)?;
                    }
                }
                let tree = git::local_snapshot(&dir, Path::new(".anvix/external/trees"), hash)?;
                self.set_override(Some(name), Some(&dir), false)?;
                expose(name, &tree)?;
                println!("{name} {}", dir.display());
                Ok(())
            }
            Push { dry_run, .. } => {
                println!("{}", repo.vendor_push(&dir, dry_run)?);
                Ok(())
            }
            Update { .. } => {
                ensure!(source.local.is_some(), "run anvix vendor edit {name} first");
                let pin = repo.vendor_update(&dir)?;
                lock::save_sources(BTreeMap::from([(name.into(), pin)]), false)?;
                self.fetch(Some(name))
            }
            Status { .. } => unreachable!(),
        }
    }
}
