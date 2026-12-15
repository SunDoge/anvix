//! Compression is a transport detail. Never hash the encoded representation
//! or replace the local CAS file, which can be reflinked into an action.
use anvix_trace as trace;
use anyhow::Result;
use mzstd::{Compressor, DecodeLimits, DecoderConfig, Decompressor, EncoderConfig, Level};
use std::io::{self, Seek};
use std::{fs, io::Read, path::Path};
use tempfile::NamedTempFile;

pub(super) const MIN_BYTES: u64 = 4096;

fn already_compressed(header: &[u8]) -> bool {
    [
        b"\x1f\x8b".as_slice(),
        b"PK\x03\x04",
        b"\x28\xb5\x2f\xfd",
        b"\xfd7zXZ\0",
        b"BZh",
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff",
        b"7z\xbc\xaf\x27\x1c",
        b"wOF2",
        b"\x04\x22\x4d\x18",
    ]
    .iter()
    .any(|magic| header.starts_with(magic))
        || (header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WEBP"))
}

pub struct Encoder {
    pub level: u8,
    codec: Option<Box<Compressor>>,
}

impl Encoder {
    pub fn new(level: u8) -> Self {
        Self { level, codec: None }
    }

    // HTTP PUT and ByteStream both need the wire length. Spool one blob at a
    // time on the calling build worker, without a second in-memory copy.
    pub fn encode(&mut self, path: &Path) -> Result<Option<NamedTempFile>> {
        if self.level == 0 {
            return Ok(None);
        }
        let mut source = fs::File::open(path)?;
        let size = source.metadata()?.len();
        if size < MIN_BYTES {
            return Ok(None);
        }
        let mut header = [0; 12];
        source.read_exact(&mut header)?;
        if already_compressed(&header) {
            return Ok(None);
        }
        source.rewind()?;
        let event = trace::span("compression", "zstd encode");
        let mut temp = NamedTempFile::new_in(".anvix")?;
        let codec = match &mut self.codec {
            Some(codec) => codec,
            slot @ None => {
                let level = Level::try_from(i32::from(self.level))?;
                slot.insert(Box::new(Compressor::new(
                    EncoderConfig::default().with_level(level),
                )?))
            }
        };
        let mut sink = codec.writer(temp.as_file_mut(), Default::default());
        io::copy(&mut source, &mut sink)?;
        sink.finish()
            .map_err(|e| anyhow::anyhow!("finishing zstd frame: {e}"))?;
        let bytes = temp.as_file().metadata()?.len();
        event.record("bytes", size);
        event.record("compressed_bytes", bytes);
        Ok((bytes < size).then_some(temp))
    }
}
pub(super) fn decoder(size: u64) -> Decompressor {
    let limits = DecodeLimits::default().with_max_output_bytes(Some(size));
    Decompressor::new(DecoderConfig::default().with_limits(limits))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compressed_signatures() {
        for h in [
            b"\x1f\x8b\x08".as_slice(),
            b"PK\x03\x04",
            b"\x28\xb5\x2f\xfd",
            b"RIFF1234WEBP",
        ] {
            assert!(already_compressed(h));
        }
        assert!(!already_compressed(b"\x7fELF"));
    }
}
