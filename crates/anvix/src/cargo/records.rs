//! Durable hints for opt-in binaries only. A stopped worker cannot observe
//! workspace writes, so never restore an inotify generation from disk.
use super::*;

const MAGIC: &[u8; 4] = b"AVC\x01";

#[derive(Serialize, Deserialize)]
struct Record {
    target: String,
    release: bool,
    recipe: String,
    workspace: String,
    binary: PathBuf,
    inputs: BTreeMap<PathBuf, Option<[u8; 32]>>,
}

pub(super) struct Probe {
    target: String,
    release: bool,
    slot: String,
    recipe: String,
    workspace: String,
}

// Bound the cold-path scan. Never follow directory symlinks or walk the
// generated cache. Files in those trees referenced by .d are checked separately.
fn workspace_stamp() -> Option<String> {
    let mut pending = vec![PathBuf::from(".")];
    let mut files = BTreeMap::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let path = entry.path();
            if files::ignored(&path) {
                continue;
            }
            let meta = entry.metadata().ok()?;
            if fingerprint::recent(&meta) || files.len() >= 16384 {
                return None;
            }
            if meta.is_dir() {
                pending.push(path.clone());
            }
            files.insert(path, fingerprint::stamp(&meta));
        }
    }
    let mut hash = blake3::Hasher::new();
    for (path, stamp) in files {
        hash.update(path.as_os_str().as_encoded_bytes())
            .update(&[0])
            .update(&stamp);
    }
    Some(hash.finalize().to_string())
}

impl Probe {
    pub(super) fn new(name: &str, release: bool, id: &str) -> Option<Self> {
        Some(Self {
            target: name.to_owned(),
            release,
            slot: key("cargo-slot", (name, release)).ok()?,
            recipe: key("cargo-dep-info-v2", (id, daemon::identity().ok()?)).ok()?,
            workspace: workspace_stamp()?,
        })
    }

    fn validate(&self, opts: &Options, dir: &Path) -> Result<Artifact, &'static str> {
        let bytes = fingerprint::cargo_record(&self.slot).ok_or("missing or damaged record")?;
        let record: Record =
            cache::decode(bytes.strip_prefix(MAGIC).ok_or("unknown record version")?)
                .map_err(|_| "invalid record")?;
        if record.recipe != self.recipe {
            return Err("recipe or environment changed");
        }
        if record.workspace != self.workspace {
            return Err("workspace changed");
        }
        let entry =
            remember_artifact(opts, dir, &record.binary).ok_or("unavailable dep-info or inputs")?;
        if entry.inputs.stamps() != record.inputs {
            return Err("input, configuration or output changed");
        }
        Ok(entry)
    }

    pub(super) fn restore(&self, opts: &Options, dir: &Path) -> Option<Artifact> {
        let event = trace::span("cargo", "SQLite dep-info");
        match self.validate(opts, dir) {
            Ok(entry) => {
                event.record("outcome", "hit");
                Some(entry)
            }
            Err(reason) => {
                event.record("outcome", "miss").record("reason", reason);
                None
            }
        }
    }

    pub(super) fn store(self, entry: &Artifact) -> Option<()> {
        if workspace_stamp()? != self.workspace || !entry.inputs.valid() {
            return None;
        }
        let record = Record {
            target: self.target,
            release: self.release,
            recipe: self.recipe,
            workspace: self.workspace,
            binary: entry.path.clone(),
            inputs: entry.inputs.stamps(),
        };
        let bytes = postcard::to_io(&record, MAGIC.to_vec()).ok()?;
        fingerprint::save_cargo_record(&self.slot, &bytes).ok()
    }
}
