//! Git revisions are shared across platforms. Tool resolutions are per host. The workspace lock covers processes,
//! the mutex serializes independent tools being resolved on Rayon.
use super::*;
use std::io::Write;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Resolution {
    version: String,
    recipe: String,
    executables: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    npm: BTreeMap<String, npm::Pin>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sources: BTreeMap<String, git::Pin>,
    format: u32,
    hosts: BTreeMap<String, BTreeMap<String, Resolution>>,
}

pub(super) fn verify(name: &str, pin: &Pin, path: &Path) -> Result<()> {
    let mut executables = BTreeMap::new();
    if name == "rust" {
        executables.insert("cargo".into(), hash(path)?);
        executables.insert(
            "rustc".into(),
            hash(&path.with_file_name(format!("rustc{}", env::consts::EXE_SUFFIX)))?,
        );
    } else {
        executables.insert(name.into(), hash(path)?);
    }
    let resolution = Resolution {
        version: pin.version.clone(),
        recipe: config_digest(pin)?,
        executables,
    };
    let _guard = WRITER.lock().unwrap();
    let mut lock = read()?;
    let host = format!(
        "{}-{}{}",
        env::consts::ARCH,
        env::consts::OS,
        if cfg!(target_env = "musl") {
            "-musl"
        } else {
            ""
        }
    );
    let tools = lock.hosts.entry(host).or_default();
    if let Some(prev) = tools.get(name) {
        if prev == &resolution {
            return Ok(());
        }
        ensure!(
            prev.recipe != resolution.recipe,
            "{name} executable differs from anvix.lock; verify the installation before removing the entry"
        );
    }
    ensure!(
        env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
        "anvix.lock needs an update for {name}"
    );
    tools.insert(name.into(), resolution);
    write(&lock)
}

static WRITER: Mutex<()> = Mutex::new(());
fn read() -> Result<Lock> {
    let file = Path::new("anvix.lock");
    ensure!(!file.is_symlink(), "refusing symlinked anvix.lock");
    let lock = if file.try_exists()? {
        serde_json::from_slice::<Lock>(&fs::read(file)?).context("invalid anvix.lock")?
    } else {
        Lock {
            format: 1,
            npm: BTreeMap::new(),
            sources: BTreeMap::new(),
            hosts: BTreeMap::new(),
        }
    };
    ensure!(lock.format == 1, "unsupported anvix.lock format");
    Ok(lock)
}

fn write(lock: &Lock) -> Result<()> {
    let file = Path::new("anvix.lock");
    let mut temp = tempfile::NamedTempFile::new_in(".")?;
    serde_json::to_writer_pretty(&mut temp, lock)?;
    writeln!(temp)?;
    temp.persist(file)?;
    Ok(())
}

pub(super) fn source(name: &str, repo: &git::Repository) -> Result<Option<git::Pin>> {
    let _guard = WRITER.lock().unwrap();
    let pin = read()?.sources.remove(name).filter(|p| repo.matches(p));
    ensure!(
        pin.is_some() || env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
        "anvix.lock needs an update for {name}"
    );
    Ok(pin)
}

pub(super) fn save_sources(pins: BTreeMap<String, git::Pin>, replace: bool) -> Result<()> {
    let _guard = WRITER.lock().unwrap();
    let mut lock = read()?;
    if replace && lock.sources == pins {
        return Ok(());
    }
    ensure!(
        env::var("ANVIX_LOCKED").as_deref() != Ok("1"),
        "cannot update anvix.lock in locked mode"
    );
    if replace {
        lock.sources = pins;
    } else {
        lock.sources.extend(pins);
    }
    write(&lock)
}

pub(super) fn packages(deps: Vec<npm::Dependency>) -> Result<npm::Packages> {
    if deps.is_empty() && !Path::new("anvix.lock").exists() {
        return Ok(npm::Packages::default());
    }
    let _guard = WRITER.lock().unwrap();
    let mut lock = read()?;
    let mut pins = BTreeMap::new();
    let locked = env::var("ANVIX_LOCKED").as_deref() == Ok("1");
    for dep in deps {
        dep.validate()?;
        let name = dep.name.clone();
        ensure!(!pins.contains_key(&name), "duplicate npm dependency {name}");
        let pin = match lock.npm.get(&name).and_then(|pin| dep.reuse(pin)) {
            Some(pin) => pin,
            None => {
                ensure!(!locked, "anvix.lock needs an update for npm {name}");
                dep.resolve()?
            }
        };
        pins.insert(name, pin);
    }
    let changed = pins != lock.npm;
    ensure!(!changed || !locked, "anvix.lock needs an npm update");
    let packages = npm::Packages::load(&pins)?;
    if changed {
        lock.npm = pins;
        write(&lock)?;
    }
    Ok(packages)
}
