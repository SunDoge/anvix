//! Record tools actually used, per host. The workspace lock covers processes,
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
    format: u32,
    hosts: BTreeMap<String, BTreeMap<String, Resolution>>,
}

pub(super) fn verify(name: &str, pin: &Pin, path: &Path) -> Result<()> {
    static WRITER: Mutex<()> = Mutex::new(());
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
        recipe: key(pin)?,
        executables,
    };
    let _guard = WRITER.lock().unwrap();
    let file = Path::new("anvix.lock");
    ensure!(!file.is_symlink(), "refusing symlinked anvix.lock");
    let mut lock = if file.try_exists()? {
        serde_json::from_slice::<Lock>(&fs::read(file)?).context("invalid anvix.lock")?
    } else {
        Lock {
            format: 1,
            hosts: BTreeMap::new(),
        }
    };
    ensure!(lock.format == 1, "unsupported anvix.lock format");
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
    let mut temp = tempfile::NamedTempFile::new_in(".")?;
    serde_json::to_writer_pretty(&mut temp, &lock)?;
    writeln!(temp)?;
    temp.persist(file)?;
    Ok(())
}
