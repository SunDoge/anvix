//! Remote cache transports. The caller owns local CAS layout and validation.
pub mod compression;
pub mod reapi;

use anvix_platform::files::safe;
use anvix_trace as trace;
use anyhow::{Context as _, Result, ensure};
use futures_util::TryStreamExt;
use opendal::{Operator, services};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    time::Duration,
};
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, allocative::Allocative)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub url: String,
    pub level: u8,
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.level <= 9, "invalid zstd compression level");
        let url = reqwest::Url::parse(&self.url)?;
        ensure!(
            matches!(url.scheme(), "s3" | "http" | "https" | "grpc" | "grpcs")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected remote cache URL without credentials, query or fragment"
        );
        Ok(())
    }
}

pub struct Network {
    operator: Operator,
    // OpenDAL's HTTP service is read-only. PUT uses the same pool.
    http_put: Option<(reqwest::Client, String)>,
}

impl Network {
    pub async fn download(&self, key: &str, path: &Path, decoded_size: Option<u64>) -> Result<()> {
        let mut stream = self
            .operator
            .reader(key)
            .await?
            .into_bytes_stream(..)
            .await?;
        let mut dest = fs::File::create(path)?;
        if let Some(size) = decoded_size {
            let _event = trace::span("compression", "zstd decode");
            let mut decoder = compression::decoder(size);
            let mut writer = decoder.writer(&mut dest);
            while let Some(bytes) = stream.try_next().await? {
                writer.write_all(&bytes)?;
            }
            writer
                .finish()
                .map_err(|e| anyhow::anyhow!("decoding zstd: {e}"))?;
            ensure!(dest.metadata()?.len() == size, "truncated remote blob");
        } else {
            while let Some(bytes) = stream.try_next().await? {
                dest.write_all(&bytes)?;
            }
        }
        Ok(())
    }

    pub async fn upload(&self, key: &str, path: &Path) -> Result<()> {
        if let Some((client, base)) = &self.http_put {
            let file = tokio::fs::File::open(path).await?;
            let response = client
                .put(format!("{base}/{key}"))
                .header(
                    reqwest::header::CONTENT_LENGTH,
                    file.metadata().await?.len(),
                )
                .body(file)
                .send()
                .await?;
            ensure!(
                response.status().is_success(),
                "cache PUT returned {}",
                response.status()
            );
        } else {
            upload_s3(&self.operator, key, path).await?;
        }
        Ok(())
    }

    pub fn open(url: &str) -> Result<Self> {
        opendal::install_default();
        let (operator, put) = if let Some(location) = url.strip_prefix("s3://") {
            let (bucket, prefix) = location.split_once('/').unwrap_or((location, ""));
            ensure!(
                !bucket.is_empty()
                    && bucket
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)),
                "invalid cache bucket"
            );
            if !prefix.is_empty() {
                safe(prefix)?;
            }
            let mut builder = services::S3::default()
                .bucket(bucket)
                .root(prefix)
                .default_region("us-east-1")
                .disable_ec2_metadata();
            if let Ok(endpoint) = env::var("AWS_ENDPOINT_URL_S3") {
                builder = builder.endpoint(&endpoint);
            }
            (
                Operator::new(builder).context("invalid S3 cache configuration")?,
                None,
            )
        } else {
            ensure!(
                url.starts_with("http://") || url.starts_with("https://"),
                "use file://, http(s)://, grpc(s):// or s3://"
            );
            let base = url.trim_end_matches('/');
            (
                Operator::new(services::Http::default().endpoint(base))
                    .context("invalid HTTP cache configuration")?,
                Some(base),
            )
        };
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30))
            .build()
            .context("initializing cache client")?;
        let transport = opendal_http_transport_reqwest::ReqwestTransport::new(client.clone());
        let context = opendal::OperationContext::default()
            .with_http_transport(opendal::HttpTransporter::new(transport));
        Ok(Self {
            operator: operator.with_context(context),
            http_put: put.map(|base| (client, base.to_owned())),
        })
    }
}

// Keep large artifacts bounded in memory. OpenDAL handles multipart writes.
async fn upload_s3(operator: &Operator, key: &str, path: &Path) -> Result<()> {
    let mut src = fs::File::open(path)?;
    let mut writer = operator.writer_with(key).chunk(8 << 20).await?;
    let result: Result<()> = async {
        let mut buf = vec![0; (src.metadata()?.len().clamp(1, 1 << 20)) as usize];
        loop {
            let len = src.read(&mut buf)?;
            if len == 0 {
                break;
            }
            writer.write_from(&buf[..len]).await?;
        }
        writer.close().await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = writer.abort().await;
    }
    result
}
