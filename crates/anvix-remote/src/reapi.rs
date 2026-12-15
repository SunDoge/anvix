//! Cache-only subset of build.bazel.remote.execution.v2 and google.bytestream.
//! Keep wire field numbers here so the CLI needs no protoc during bootstrap.
use crate::compression;
use anvix_platform::files::safe;
use anvix_trace as trace;
use anyhow::{Context as _, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use prost::Message;
use sha2::{Digest as _, Sha256};
use tonic::{
    Request,
    client::Grpc,
    codegen::http::uri::PathAndQuery,
    transport::{Channel, ClientTlsConfig, Endpoint},
};
use tonic_prost::ProstCodec;

/// A logical output and its immutable local CAS file.
pub struct Upload<'a> {
    pub path: &'a Path,
    pub source: PathBuf,
    pub executable: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct Digest {
    #[prost(string, tag = "1")]
    hash: String,
    #[prost(int64, tag = "2")]
    size: i64,
}
#[derive(Clone, Message)]
struct Action {
    #[prost(message, required, tag = "1")]
    command: Digest,
    #[prost(message, required, tag = "2")]
    root: Digest,
    #[prost(bytes, tag = "9")]
    salt: Vec<u8>,
}
#[derive(Clone, Message)]
struct CacheCommand {
    #[prost(string, repeated, tag = "1")]
    args: Vec<String>,
}
#[derive(Clone, Message)]
struct OutputFile {
    #[prost(string, tag = "1")]
    path: String,
    #[prost(message, required, tag = "2")]
    digest: Digest,
    #[prost(bool, tag = "4")]
    executable: bool,
}
#[derive(Clone, Message)]
struct ActionResult {
    #[prost(message, repeated, tag = "2")]
    files: Vec<OutputFile>,
    #[prost(int32, tag = "4")]
    exit_code: i32,
    #[prost(bytes, tag = "5")]
    stdout: Vec<u8>,
}
#[derive(Clone, Message)]
struct Get {
    #[prost(string, tag = "1")]
    instance: String,
    #[prost(message, required, tag = "2")]
    action: Digest,
    #[prost(bool, tag = "3")]
    inline_stdout: bool,
}
#[derive(Clone, Message)]
struct Update {
    #[prost(string, tag = "1")]
    instance: String,
    #[prost(message, required, tag = "2")]
    action: Digest,
    #[prost(message, required, tag = "3")]
    result: ActionResult,
}
#[derive(Clone, Message)]
struct ReadRequest {
    #[prost(string, tag = "1")]
    resource: String,
}
#[derive(Clone, Message)]
struct ReadResponse {
    #[prost(bytes, tag = "10")]
    data: Vec<u8>,
}
#[derive(Clone, Message)]
struct WriteRequest {
    #[prost(string, tag = "1")]
    resource: String,
    #[prost(int64, tag = "2")]
    offset: i64,
    #[prost(bool, tag = "3")]
    finish: bool,
    #[prost(bytes, tag = "10")]
    data: Vec<u8>,
}
#[derive(Clone, Message)]
struct WriteResponse {
    #[prost(int64, tag = "1")]
    committed: i64,
}
impl Digest {
    fn bytes(bytes: &[u8]) -> Self {
        Self {
            hash: hex::encode(Sha256::digest(bytes)),
            size: bytes.len() as i64,
        }
    }
    fn action(id: &str) -> Self {
        let command = CacheCommand {
            args: vec!["anvix".into(), "cache".into(), id.into()],
        };
        Self::bytes(
            &Action {
                command: Self::bytes(&command.encode_to_vec()),
                root: Self::bytes(&[]),
                salt: b"anvix-cache-v1".to_vec(),
            }
            .encode_to_vec(),
        )
    }
    fn file(path: &Path) -> Result<Self> {
        let mut file = fs::File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0; 128 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(Self {
            hash: hex::encode(hasher.finalize()),
            size: file.metadata()?.len().try_into()?,
        })
    }
}
#[derive(Clone, Message)]
struct GetCapabilities {
    #[prost(string, tag = "1")]
    instance: String,
}
#[derive(Clone, Message)]
struct ServerCapabilities {
    #[prost(message, optional, tag = "1")]
    cache: Option<CacheCapabilities>,
}
#[derive(Clone, Message)]
struct CacheCapabilities {
    #[prost(int32, repeated, tag = "6")]
    supported_compressors: Vec<i32>,
}

pub struct Client {
    zstd: tokio::sync::OnceCell<bool>,
    channel: Channel,
    instance: String,
}
const GET: &str = "/build.bazel.remote.execution.v2.ActionCache/GetActionResult";
const PUT: &str = "/build.bazel.remote.execution.v2.ActionCache/UpdateActionResult";
const READ: &str = "/google.bytestream.ByteStream/Read";
const WRITE: &str = "/google.bytestream.ByteStream/Write";

impl Client {
    pub fn open(url: &str) -> Result<Self> {
        let address = reqwest::Url::parse(url)?;
        let host = address.host().context("missing REAPI host")?;
        let tls = address.scheme() == "grpcs";
        ensure!(
            address.username().is_empty()
                && address.password().is_none()
                && address.query().is_none(),
            "expected grpc(s)://host:port/instance"
        );
        let endpoint = format!(
            "{}://{host}:{}",
            if tls { "https" } else { "http" },
            address.port().unwrap_or(if tls { 443 } else { 80 })
        );
        let mut endpoint = Endpoint::from_shared(endpoint)?
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30));
        if tls {
            endpoint = endpoint.tls_config(ClientTlsConfig::new().with_native_roots())?
        }
        Ok(Self {
            zstd: tokio::sync::OnceCell::new(),
            channel: endpoint.connect_lazy(),
            instance: address.path().trim_matches('/').to_owned(),
        })
    }
    fn prefix(&self) -> String {
        if self.instance.is_empty() {
            String::new()
        } else {
            format!("{}/", self.instance)
        }
    }
    async fn client(&self) -> Result<Grpc<Channel>> {
        let mut grpc = Grpc::new(self.channel.clone()).max_decoding_message_size(16 << 20);
        grpc.ready().await?;
        Ok(grpc)
    }

    async fn supports_zstd(&self) -> bool {
        *self
            .zstd
            .get_or_init(|| async {
                let Ok(mut client) = self.client().await else {
                    return false;
                };
                let req = GetCapabilities {
                    instance: self.instance.clone(),
                };
                let path = PathAndQuery::from_static(
                    "/build.bazel.remote.execution.v2.Capabilities/GetCapabilities",
                );
                client
                    .unary(
                        Request::new(req),
                        path,
                        ProstCodec::<_, ServerCapabilities>::default(),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.into_inner().cache)
                    .is_some_and(|cache| cache.supported_compressors.contains(&1))
            })
            .await
    }
    pub async fn fetch(&self, id: &str) -> Result<(Vec<u8>, BTreeMap<PathBuf, Digest>)> {
        let get = Get {
            instance: self.instance.clone(),
            action: Digest::action(id),
            inline_stdout: true,
        };
        let result: ActionResult = self
            .client()
            .await?
            .unary(
                Request::new(get),
                PathAndQuery::from_static(GET),
                ProstCodec::default(),
            )
            .await?
            .into_inner();
        ensure!(result.exit_code == 0, "failed remote action");
        let mut files = BTreeMap::new();
        for file in result.files {
            safe(&file.path)?;
            ensure!(
                files
                    .insert(PathBuf::from(file.path), file.digest)
                    .is_none(),
                "duplicate remote output"
            );
        }
        Ok((result.stdout, files))
    }

    pub async fn read(&self, digest: &Digest, path: &Path, enabled: bool) -> Result<()> {
        ensure!(
            digest.size >= 0
                && digest.hash.len() == 64
                && digest.hash.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid REAPI digest"
        );
        if enabled
            && digest.size >= compression::MIN_BYTES as i64
            && self.supports_zstd().await
            && self.read_blob(digest, path, true).await.is_ok()
        {
            return Ok(());
        }
        self.read_blob(digest, path, false).await
    }

    async fn read_blob(&self, digest: &Digest, path: &Path, compressed: bool) -> Result<()> {
        let kind = if compressed {
            "compressed-blobs/zstd"
        } else {
            "blobs"
        };
        let req = ReadRequest {
            resource: format!("{}{kind}/{}/{}", self.prefix(), digest.hash, digest.size),
        };
        let mut stream = self
            .client()
            .await?
            .server_streaming(
                Request::new(req),
                PathAndQuery::from_static(READ),
                ProstCodec::<_, ReadResponse>::default(),
            )
            .await?
            .into_inner();
        let mut dest = CheckedOutput {
            file: fs::File::create(path)?,
            remaining: digest.size,
            hash: Sha256::new(),
        };
        if compressed {
            let _event = trace::span("compression", "zstd decode");
            let mut decoder = compression::decoder(digest.size as u64);
            let mut writer = decoder.writer(&mut dest);
            while let Some(chunk) = stream.message().await? {
                writer.write_all(&chunk.data)?;
            }
            writer
                .finish()
                .map_err(|e| anyhow::anyhow!("decoding REAPI zstd: {e}"))?;
        } else {
            while let Some(chunk) = stream.message().await? {
                dest.write_all(&chunk.data)?;
            }
        }
        ensure!(
            dest.remaining == 0 && hex::encode(dest.hash.finalize()) == digest.hash,
            "REAPI digest mismatch"
        );
        Ok(())
    }

    async fn write(
        &self,
        digest: &Digest,
        path: &Path,
        encoder: &mut compression::Encoder,
    ) -> Result<()> {
        if digest.size == 0 {
            return Ok(());
        }
        if encoder.level != 0
            && digest.size >= compression::MIN_BYTES as i64
            && self.supports_zstd().await
            && let Some(temp) = encoder.encode(path)?
            && self.write_blob(digest, temp.path(), true).await.is_ok()
        {
            return Ok(());
        }
        self.write_blob(digest, path, false).await
    }
    async fn write_blob(&self, digest: &Digest, path: &Path, compressed: bool) -> Result<()> {
        let kind = if compressed {
            "compressed-blobs/zstd"
        } else {
            "blobs"
        };
        let resource = format!(
            "{}uploads/{}/{kind}/{}/{}",
            self.prefix(),
            uuid::Uuid::new_v4(),
            digest.hash,
            digest.size
        );
        let file = fs::File::open(path)?;
        // Resource names identify raw bytes, offsets count bytes on the wire.
        let size: i64 = file.metadata()?.len().try_into()?;
        let chunks = futures_util::stream::unfold((file, 0i64), move |(mut file, offset)| {
            let resource = resource.clone();
            async move {
                if offset >= size {
                    return None;
                }
                let mut data = vec![0; (size - offset).min(256 * 1024) as usize];
                file.read_exact(&mut data).ok()?;
                let next = offset + data.len() as i64;
                Some((
                    WriteRequest {
                        resource,
                        offset,
                        finish: next == size,
                        data,
                    },
                    (file, next),
                ))
            }
        });
        let reply: WriteResponse = self
            .client()
            .await?
            .client_streaming(
                Request::new(chunks),
                PathAndQuery::from_static(WRITE),
                ProstCodec::default(),
            )
            .await?
            .into_inner();
        ensure!(
            reply.committed == size || (compressed && reply.committed == -1),
            "incomplete REAPI write"
        );
        Ok(())
    }

    pub async fn upload(
        &self,
        id: &str,
        entries: &[Upload<'_>],
        manifest: &Path,
        level: u8,
    ) -> Result<()> {
        let mut files = vec![];
        let mut sent = BTreeMap::new();
        let mut encoder = compression::Encoder::new(level);
        for entry in entries {
            let digest = if let Some(d) = sent.get(&entry.source) {
                Digest::clone(d)
            } else {
                let digest = Digest::file(&entry.source)?;
                self.write(&digest, &entry.source, &mut encoder).await?;
                sent.insert(&entry.source, digest.clone());
                digest
            };
            files.push(OutputFile {
                path: entry
                    .path
                    .to_str()
                    .context("non-UTF8 remote output")?
                    .replace(std::path::MAIN_SEPARATOR, "/"),
                digest,
                executable: entry.executable,
            });
        }
        let result = ActionResult {
            files,
            exit_code: 0,
            stdout: fs::read(manifest)?,
        };
        let req = Update {
            instance: self.instance.clone(),
            action: Digest::action(id),
            result,
        };
        self.client()
            .await?
            .unary(
                Request::new(req),
                PathAndQuery::from_static(PUT),
                ProstCodec::<_, ActionResult>::default(),
            )
            .await?;
        Ok(())
    }
}

struct CheckedOutput {
    file: fs::File,
    remaining: i64,
    hash: Sha256,
}
impl Write for CheckedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as i64 > self.remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "oversize REAPI blob",
            ));
        }
        let n = self.file.write(bytes)?;
        self.hash.update(&bytes[..n]);
        self.remaining -= n as i64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
