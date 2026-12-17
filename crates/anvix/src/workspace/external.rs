//! External sources are pinned independently from the ordered patch stack.
//! Only a completely prepared tree is visible to build actions.
use super::*;
use graph::{Kind, Rule};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub name: String,
    source: Origin,
    #[serde(default, rename = "buildFile")]
    build_file: bool,
    #[serde(skip)]
    local: Option<PathBuf>,
    #[serde(skip)]
    snapshot: std::sync::Arc<std::sync::OnceLock<String>>,
    #[serde(default)]
    patches: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Origin {
    Git(git::Repository),
    Http {
        archive: archive::Archive,
        #[serde(rename = "stripPrefix")]
        strip_prefix: Option<String>,
    },
}

impl Source {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(graph::valid(&self.name), "invalid external source name");
        for patch in &self.patches {
            safe(patch)?;
        }
        match &self.source {
            Origin::Git(repo) => repo.validate(),
            Origin::Http {
                archive,
                strip_prefix,
            } => {
                if let Some(prefix) = strip_prefix {
                    safe(prefix)?;
                }
                archive.validate_source()
            }
        }
    }

    fn prepare(&self, fetch: bool) -> Result<String> {
        if let Some(dir) = &self.local {
            ensure!(
                env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
                "local override for {} forbidden in locked mode",
                self.name
            );
            incremental::track(|_| None);
            if let Some(snapshot) = self.snapshot.get() {
                return Ok(snapshot.clone());
            }
            progress!("LOCAL", "{} {}", self.name, dir.display());
            let snapshot = git::local_snapshot(dir, Path::new(".anvix/external/trees"), hash)?;
            return Ok(self.snapshot.get_or_init(|| snapshot).clone());
        }
        if let Origin::Git(repo) = &self.source
            && repo.commit.is_none()
        {
            if let Some(pin) = lock::source(&self.name, repo)? {
                return self.prepare_origin(&Origin::Git(repo.pinned(&pin)?), fetch);
            }
            if fetch {
                let pin = repo.resolve()?;
                let tree = self.prepare_origin(&Origin::Git(repo.pinned(&pin)?), true)?;
                lock::save_sources(BTreeMap::from([(self.name.clone(), pin)]), false)?;
                return Ok(tree);
            }
        }
        self.prepare_origin(&self.source, fetch)
    }

    fn prepare_origin(&self, origin: &Origin, fetch: bool) -> Result<String> {
        let mut patches = vec![];
        for patch in &self.patches {
            let file = Path::new(patch);
            incremental::track(|s| s.file(file));
            patches.push((
                file,
                hash(file).with_context(|| format!("reading patch {patch}"))?,
            ));
        }
        let id = key("external-v1", (config_digest(origin)?, &patches))?;
        let dest = format!(".anvix/external/trees/{id}");
        if !fetch {
            return Ok(dest);
        }
        incremental::track(|s| s.add(Path::new(&dest)));
        if Path::new(&dest).is_dir() {
            return Ok(dest);
        }
        let _span = trace::span("external", &self.name);
        fs::create_dir_all(".anvix/external/trees")?;
        let tmp = tempfile::tempdir_in(".anvix/external")?;
        let stage = tmp.path().join("tree");
        fs::create_dir(&stage)?;
        let root = match origin {
            Origin::Git(repo) => {
                progress!(
                    "FETCH",
                    "{} {}",
                    self.name,
                    repo.commit.as_deref().unwrap_or_default()
                );
                repo.export(&self.name, tmp.path(), &stage)?;
                stage
            }
            Origin::Http {
                archive,
                strip_prefix,
            } => {
                archive.extract(&stage)?;
                let root = stage.join(strip_prefix.as_deref().unwrap_or(""));
                ensure!(root.is_dir(), "missing stripPrefix in {}", self.name);
                root
            }
        };
        validate_tree(&root)?;
        for (i, (patch, digest)) in patches.iter().enumerate() {
            let bytes = fs::read(patch)?;
            ensure!(
                blake3::hash(&bytes).to_hex().as_str() == digest,
                "patch changed: {}",
                patch.display()
            );
            let copy = tmp.path().join(format!("{i}.patch"));
            fs::write(&copy, bytes)?;
            git::apply(&root, &copy)
                .and_then(|_| validate_tree(&root))
                .with_context(|| format!("applying {} to {}", patch.display(), self.name))?;
        }
        fs::rename(root, &dest)?;
        Ok(dest)
    }
}

// Reject links before the next patch can traverse them.
fn validate_tree(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        ensure!(
            !entry.file_name().eq_ignore_ascii_case(".git"),
            "unexpected .git in source"
        );
        if ty.is_dir() {
            validate_tree(&entry.path())?;
        } else {
            ensure!(
                ty.is_file(),
                "unsupported source link {}",
                entry.path().display()
            );
        }
    }
    Ok(())
}

// Cargo compares mtimes. Switching a symlink back to an older snapshot can
// leave a newer binary in use. Export fresh files only when the pin changes,
// isolating build-script writes from the shared snapshot at the same time.
fn expose(name: &str, tree: &str) -> Result<()> {
    const STAMP: &str = ".anvix-source";
    let base = Path::new(".anvix/external/by-name");
    fs::create_dir_all(base)?;
    ensure!(!base.is_symlink(), "refusing symlinked {}", base.display());
    let dest = base.join(name);
    let stamp = dest.join(STAMP);
    let existing = dest.symlink_metadata().is_ok();
    if existing {
        ensure!(
            !dest.is_symlink() && !stamp.is_symlink() && stamp.is_file(),
            "refusing to replace {}",
            dest.display()
        );
        if fs::read_to_string(&stamp)? == tree {
            incremental::track(|s| s.add(&stamp));
            return Ok(());
        }
    }

    // The workspace lock serializes publishers. Keep the previous export
    // available until the replacement has been fully staged.
    let tmp = tempfile::tempdir_in(base)?;
    let stage = tmp.path().join("new");
    fs::create_dir(&stage)?;
    git::export_files(Path::new(tree), &stage)?;
    let marker = stage.join(STAMP);
    ensure!(!marker.exists(), "{name} contains reserved file {STAMP}");
    fs::write(marker, tree)?;
    let old = tmp.path().join("old");
    if existing {
        fs::rename(&dest, &old)?;
    }
    if let Err(err) = fs::rename(&stage, &dest) {
        if existing {
            fs::rename(old, &dest)?;
        }
        return Err(err.into());
    }
    incremental::track(|s| s.add(&stamp));
    Ok(())
}

impl Config {
    pub fn external_loader(&self) -> impl Fn(&str) -> Result<String> + use<> {
        let sources = self.sources.clone();
        move |name| {
            sources
                .get(name)
                .with_context(|| format!("unknown external source {name}"))?
                .prepare(true)
        }
    }

    fn source(&self, name: &str) -> Result<&Source> {
        self.sources
            .get(name)
            .with_context(|| format!("unknown external source {name}"))
    }

    pub fn fetch(&self, name: Option<&str>) -> Result<()> {
        let sources = match name {
            Some(name) => vec![self.source(name)?],
            None => self.sources.values().collect(),
        };
        for source in sources {
            let tree = source.prepare(true)?;
            expose(&source.name, &tree)?;
            println!("{} {}", source.name, tree);
        }
        Ok(())
    }

    pub fn is_patch(&self, file: &Path) -> bool {
        self.sources
            .values()
            .any(|s| s.patches.iter().any(|p| Path::new(p) == file))
    }

    pub fn resolve_sources(
        &self,
        nodes: &mut indexmap::IndexMap<String, std::sync::Arc<Rule>>,
        fetch: bool,
    ) -> Result<()> {
        let mut paths = BTreeMap::new();
        let mut exposed = BTreeSet::new();
        for (label, rule) in nodes {
            if let Some(opts) = rule.kind.cargo() {
                for name in &opts.external_sources {
                    if exposed.insert(name.clone()) {
                        let source = self.source(name)?;
                        if fetch {
                            let tree = source.prepare(true)?;
                            expose(name, &tree)?;
                            paths.insert(name.clone(), tree);
                        }
                    }
                }
            }
            let mut resolve = |file: &mut String| -> Result<()> {
                let Some(reference) = file.strip_prefix("@external/") else {
                    return Ok(());
                };
                let (name, path) = reference.split_once('/').unwrap_or((reference, ""));
                if !path.is_empty() {
                    safe(path)?;
                }
                let root = match paths.entry(name.to_owned()) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(self.source(name)?.prepare(fetch)?)
                    }
                };
                let prefix = "../".repeat(Path::new(graph::package(label)).components().count());
                *file = format!("{prefix}{root}/{path}");
                Ok(())
            };
            let rule = std::sync::Arc::make_mut(rule);
            rule.srcs.iter_mut().try_for_each(&mut resolve)?;
            if let Kind::CcBinary(cc)
            | Kind::CcLibrary(cc)
            | Kind::CcShared(cc)
            | Kind::CcTest(cc) = &mut rule.kind
            {
                cc.hdrs
                    .iter_mut()
                    .chain(&mut cc.includes)
                    .chain(&mut cc.public_includes)
                    .try_for_each(resolve)?;
            }
        }
        Ok(())
    }
}

mod commands;
mod vendor;

impl Config {
    pub fn prepare_package(&self, dir: &Path) -> Result<()> {
        if let Ok(relative) = dir.strip_prefix(".anvix") {
            let path = relative
                .strip_prefix("external/by-name")
                .context("invalid external package")?;
            let name = path
                .iter()
                .next()
                .and_then(|s| s.to_str())
                .context("missing external source")?;
            let source = self.source(name)?;
            ensure!(
                source.build_file,
                "external BUILD.ts or BUILD.tyl requires buildFile: true for {name}"
            );
            let tree = source.prepare(true)?;
            expose(name, &tree)?;
            ensure!(
                files::has_graph(dir),
                "missing external {}/BUILD.ts or BUILD.tyl",
                dir.display()
            );
        }
        Ok(())
    }
}
