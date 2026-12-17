//! Connect editable Git checkouts to the ordinary external-source override path.
use super::*;
mod progress;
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
        if !matches!(command, Status { .. }) {
            ensure!(
                env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
                "vendor changes forbidden in locked mode"
            );
        }
        let name = match &command {
            Status { name } => return self.vendor_status(name.as_deref()),
            Save { name } => return self.vendor_save(name.as_deref()),
            Restore { name } => return self.vendor_restore(name.as_deref()),
            Edit { name, .. } | Push { name, .. } | Update { name } => name.as_str(),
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
                self.enable_vendor(name, &dir)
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
            Status { .. } | Save { .. } | Restore { .. } => unreachable!(),
        }
    }
    fn enable_vendor(&self, name: &str, dir: &Path) -> Result<()> {
        let tree = git::local_snapshot(dir, Path::new(".anvix/external/trees"), hash)?;
        self.set_override(Some(name), Some(dir), false)?;
        expose(name, &tree)?;
        println!("{name} {}", dir.display());
        Ok(())
    }
}
