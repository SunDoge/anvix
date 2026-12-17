use super::*;
use petgraph::{algo::toposort, graphmap::DiGraphMap};

#[derive(Deserialize)]
struct Pins {
    #[serde(default)]
    sources: BTreeMap<String, git::Pin>,
}

impl Config {
    pub(super) fn repo_pin(&self, only: Option<&str>, cargo_package: Option<&str>) -> Result<()> {
        if let Some(name) = only {
            self.source(name)?;
        }
        let mut pins = BTreeMap::new();
        for (name, source) in &self.sources {
            if only.is_some_and(|n| n != name) {
                continue;
            }
            let dir = directory(name);
            if !progress::active(source, &dir) {
                ensure!(only.is_none(), "run anvix repo edit {name} first");
                continue;
            }
            let repo = self.managed_repo(name)?;
            pins.insert(
                name.clone(),
                repo.repo_pin(&dir)
                    .with_context(|| format!("pinning {name}"))?,
            );
        }
        ensure!(!pins.is_empty(), "no active repository checkouts");
        if let Some(package) = cargo_package {
            let name = only.context("--cargo-package requires a repository name")?;
            // Read both locks before invoking a tool that can change Cargo.lock.
            lock::source(name, self.managed_repo(name)?)?;
            update_cargo(&pins[name], package, &directory(name))?;
        }
        let summary = pins
            .iter()
            .map(|(name, pin)| format!("{name} {}", pin.commit))
            .collect::<Vec<_>>();
        lock::save_sources(pins, false)?;
        for line in summary {
            println!("{line}");
        }
        Ok(())
    }

    pub(super) fn repo_publish(&self, dry_run: bool) -> Result<()> {
        let mut jobs = BTreeMap::new();
        let mut remotes = BTreeMap::new();
        let mut active = BTreeMap::new();
        let mut graph = DiGraphMap::<&str, ()>::new();
        const ROOT: &str = ".";
        jobs.insert(ROOT, git::Publication::new(Path::new("."))?);
        graph.add_node(ROOT);
        for (name, source) in &self.sources {
            let Origin::Git(repo) = &source.source else {
                continue;
            };
            remotes.insert(repo.url(), repo);
            let dir = directory(name);
            if !progress::active(source, &dir) {
                continue;
            }
            let repo = self.managed_repo(name)?;
            let pin = repo.repo_pin(&dir)?;
            ensure!(
                lock::source(name, repo)?.as_ref() == Some(&pin),
                "run anvix repo pin {name} and commit anvix.lock first"
            );
            ensure!(
                active.insert(repo.url(), name.as_str()).is_none(),
                "multiple active checkouts for {}",
                repo.url()
            );
            let job = git::Publication::new(&dir)?;
            ensure!(job.head == pin.commit, "{name} changed during analysis");
            jobs.insert(name.as_str(), job);
            graph.add_edge(name.as_str(), ROOT, ());
        }
        ensure!(!active.is_empty(), "no active repository checkouts");
        let mut checks = BTreeMap::new();
        for (&name, job) in &jobs {
            let locks = job.locks()?;
            if name == ROOT {
                ensure!(
                    locks.first() == Some(&fs::read("anvix.lock")?),
                    "commit anvix.lock before publishing"
                );
            }
            let mut required = BTreeSet::new();
            for bytes in locks {
                let pins: Pins = serde_json::from_slice(&bytes)
                    .with_context(|| format!("invalid committed anvix.lock in {name}"))?;
                for pin in pins.sources.into_values() {
                    // Never contact a URL supplied only by a historical lockfile.
                    let (&url, _) = remotes
                        .get_key_value(pin.url())
                        .with_context(|| format!("undeclared Git source in {name} lock history"))?;
                    if let Some(&dep) = active.get(url) {
                        jobs[dep].contains(&pin.commit)?;
                        graph.add_edge(dep, name, ());
                    }
                    required.insert((url, pin.commit));
                }
            }
            checks.insert(name, required);
        }
        let order = toposort(&graph, None).map_err(|cycle| {
            anyhow::anyhow!("repository dependency cycle at {}", cycle.node_id())
        })?;
        for &name in &order {
            let job = &jobs[name];
            println!(
                "{} {name} {} {}",
                if dry_run { "plan" } else { "check" },
                job.branch(),
                job.head
            );
            if !dry_run {
                job.push(true).with_context(|| format!("checking {name}"))?;
            }
        }
        if dry_run {
            return Ok(());
        }
        let mut verified = BTreeSet::new();
        for name in order {
            for (url, commit) in &checks[name] {
                if verified.insert((*url, commit)) {
                    remotes[url].verify_remote(commit)?;
                }
            }
            jobs[name]
                .push(false)
                .with_context(|| format!("publishing {name}"))?;
            println!("published {name} {}", jobs[name].head);
        }
        Ok(())
    }
}

// Let Cargo resolve all crates from the same Git source. The URL substitution
// applies only to this process and never changes the identity in Cargo.lock.
fn update_cargo(pin: &git::Pin, package: &str, dir: &Path) -> Result<()> {
    #[derive(Deserialize)]
    struct Packages {
        package: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        source: Option<String>,
    }
    let revision = || -> Result<String> {
        ensure!(
            !Path::new("Cargo.lock").is_symlink(),
            "refusing symlinked Cargo.lock"
        );
        let lock: Packages = toml::from_str(&fs::read_to_string("Cargo.lock")?)?;
        let mut matches = lock.package.iter().filter(|p| p.name == package);
        let source = matches
            .next()
            .and_then(|p| p.source.as_deref())
            .context("expected an existing Git package in Cargo.lock")?;
        let (url, rev) = source
            .rsplit_once('#')
            .context("expected a Git revision in Cargo.lock")?;
        ensure!(
            matches.next().is_none()
                && url
                    .strip_prefix("git+")
                    .map(|s| s.split('?').next().unwrap())
                    == Some(pin.url()),
            "expected one Cargo package {package} from {}",
            pin.url()
        );
        Ok(rev.to_owned())
    };
    revision()?;
    let mut cmd = std::process::Command::new("cargo");
    cmd.args(["update", "-p", package, "--precise", &pin.commit]);
    if env::var("ANVIX_OFFLINE").as_deref() == Ok("1") {
        cmd.arg("--offline");
    }
    pin.use_local_git(&mut cmd, dir)?;
    ensure!(cmd.status()?.success(), "cargo update failed for {package}");
    ensure!(
        revision()? == pin.commit,
        "Cargo.lock did not resolve to the pinned HEAD"
    );
    Ok(())
}
