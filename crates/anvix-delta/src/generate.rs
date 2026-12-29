use super::*;

fn emit(file: &mut File, value: &impl Serialize) -> Result<()> {
    let buf = postcard::to_stdvec(value)?;
    ensure!(buf.len() <= MAX_RECORD, "oversize delta record");
    file.write_all(&(buf.len() as u32).to_le_bytes())?;
    file.write_all(&buf)?;
    Ok(())
}

fn encode(algorithm: Algorithm, old: &[u8], new: &[u8]) -> Result<(Action, Vec<u8>)> {
    let mut encoder = zstd::bulk::Compressor::new(6)?;
    let full = encoder.compress(new)?;
    if old.is_empty() || new.is_empty() {
        return Ok((Action::Full, full));
    }
    let (decoded, patch) = match algorithm {
        Algorithm::Bsdiff => {
            let mut diff = Vec::new();
            bsdiff::diff(old, new, &mut diff)?;
            if diff.len() > MAX_FILE * 2 {
                return Ok((Action::Full, full));
            }
            (diff.len(), encoder.compress(&diff)?)
        }
        Algorithm::Zstd => {
            let mut frame = zstd::stream::write::Encoder::with_ref_prefix(Vec::new(), 6, old)?;
            frame.long_distance_matching(true)?;
            frame.window_log((old.len() + new.len()).next_power_of_two().ilog2().max(20))?;
            frame.set_pledged_src_size(Some(new.len() as u64))?;
            frame.write_all(new)?;
            (new.len(), frame.finish()?)
        }
    };
    if patch.len() < full.len() {
        Ok((
            Action::Diff {
                decoded: decoded as u32,
            },
            patch,
        ))
    } else {
        Ok((Action::Full, full))
    }
}

/// Generate a new versioned patch. Both inputs must be regular files or
/// both must be directories. Keep the output outside the input trees.
pub fn create(
    base: impl AsRef<Path>,
    target: impl AsRef<Path>,
    output: impl AsRef<Path>,
    algorithm: Algorithm,
) -> Result<()> {
    let output = output.as_ref();
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(!output.try_exists()?, "delta output already exists");
    let old = Tree::scan(base.as_ref())?;
    let new = Tree::scan(target.as_ref())?;
    ensure!(
        old.directory == new.directory,
        "delta inputs must both be files or both be directories"
    );
    if old.directory {
        let dir = parent.canonicalize()?;
        for tree in [&old, &new] {
            ensure!(
                !dir.starts_with(tree.root.canonicalize()?),
                "delta output inside input directory"
            );
        }
    }
    let index: BTreeMap<_, _> = old.files.iter().map(|(p, h)| (h, p)).collect();
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let file = tmp.as_file_mut();
    file.write_all(MAGIC)?;
    emit(
        file,
        &Header {
            algorithm,
            directory: old.directory,
            base: old.fingerprint(),
            count: new.files.len() as u32,
        },
    )?;
    for (path, hash) in &new.files {
        let meta = new.path(path).metadata()?;
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o777
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        let (action, payload) = if let Some(source) = index.get(hash) {
            (Action::Reuse((*source).clone()), vec![])
        } else {
            let data = new.read(path)?;
            let source = if old.files.contains_key(path) {
                old.read(path)?
            } else {
                vec![]
            };
            encode(algorithm, &source, &data)?
        };
        emit(
            file,
            &Record {
                path: path.clone(),
                mode,
                hash: *hash,
                size: meta.len() as u32,
                bytes: payload.len() as u32,
                action,
            },
        )?;
        file.write_all(&payload)?;
    }
    file.rewind()?;
    let checksum = blake3::Hasher::new().update_reader(&mut *file)?.finalize();
    file.write_all(checksum.as_bytes())?;
    tmp.persist_noclobber(output)?;
    Ok(())
}
