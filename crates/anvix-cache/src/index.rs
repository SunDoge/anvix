//! Local and remote action indexes share one versioned Postcard schema.
use super::Manifest;
use anyhow::{Context, Result, ensure};
use quick_cache::sync::Cache;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

const MAGIC: &[u8; 4] = b"AVM\x01";
const HEADER: usize = MAGIC.len() + blake3::OUT_LEN;
type Sizes = BTreeMap<[u8; 32], u64>;
type Index = (Manifest, Sizes);
static HOT: OnceLock<Cache<blake3::Hash, Arc<Manifest>>> = OnceLock::new();

#[cfg(target_os = "linux")]
pub(super) fn enable_memory_index() {
    HOT.get_or_init(|| Cache::new(512));
}

fn checksum(id: &str, payload: &[u8]) -> blake3::Hash {
    blake3::Hasher::new()
        .update(MAGIC)
        .update(id.as_bytes())
        .update(&[0])
        .update(payload)
        .finalize()
}

pub(super) fn encode(id: &str, entries: &Manifest, sizes: &Sizes) -> Result<Vec<u8>> {
    let mut data = MAGIC.to_vec();
    data.resize(HEADER, 0);
    let mut data = postcard::to_io(&(entries, sizes), data)?;
    let digest = checksum(id, &data[HEADER..]);
    data[MAGIC.len()..HEADER].copy_from_slice(digest.as_bytes());
    Ok(data)
}

fn verified<'a>(id: &str, data: &'a [u8]) -> Result<(blake3::Hash, &'a [u8])> {
    let (expected, payload) = data
        .strip_prefix(MAGIC)
        .and_then(|d| d.split_at_checked(blake3::OUT_LEN))
        .context("invalid manifest")?;
    let digest = checksum(id, payload);
    ensure!(expected == digest.as_bytes(), "invalid manifest");
    Ok((digest, payload))
}

pub(super) fn remote(id: &str, data: &[u8]) -> Result<Index> {
    super::decode(verified(id, data)?.1)
}

pub(super) fn local(id: &str, data: &[u8]) -> Result<Arc<Manifest>> {
    // Always verify the current bytes, even when a decoded copy is resident.
    let (digest, payload) = verified(id, data)?;
    let hot = HOT.get().filter(|_| data.len() <= 16 * 1024);
    if let Some(entries) = hot.and_then(|cache| cache.get(&digest)) {
        return Ok(entries);
    }
    let (entries, sizes): Index = super::decode(payload)?;
    ensure!(sizes.is_empty(), "invalid manifest");
    let entries = Arc::new(entries);
    if let Some(cache) = hot {
        cache.insert(digest, entries.clone());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify_even_on_memory_hits() {
        #[cfg(target_os = "linux")]
        enable_memory_index();
        let entries = Manifest::from([(
            "out".into(),
            crate::Entry {
                digest: [0xab; 32],
                mode: 0o755,
            },
        )]);
        let mut data = encode("id", &entries, &Sizes::new()).unwrap();
        assert!(*local("id", &data).unwrap() == entries);
        assert!(local("other", &data).is_err());
        assert!(local("id", b"[]").is_err());
        assert!(local("id", &data[..HEADER - 1]).is_err());
        data[HEADER + 1] ^= 1;
        assert!(local("id", &data).is_err());
        let sizes = Sizes::from([([0xab; 32], 2048)]);
        let compressed = encode("id", &entries, &sizes).unwrap();
        assert!(local("id", &compressed).is_err());
        assert!(remote("id", &compressed).unwrap() == (entries, sizes));
        assert!(crate::decode::<bool>(&[1, 0]).is_err());
    }
}
