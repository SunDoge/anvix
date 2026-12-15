//! Start the shared Rayon pool lazily. A daemon client never needs worker
//! threads, but large globs can run before the async build runtime exists.
use anyhow::{Result, ensure};
use std::sync::OnceLock;

static JOBS: OnceLock<usize> = OnceLock::new();
static READY: OnceLock<Result<(), String>> = OnceLock::new();

pub fn configure(count: usize) -> Result<()> {
    ensure!(JOBS.set(count).is_ok(), "jobs already configured");
    Ok(())
}

pub fn jobs() -> usize {
    JOBS.get().copied().unwrap_or_default()
}

pub fn start() -> Result<()> {
    READY
        .get_or_init(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(jobs())
                .thread_name(|i| format!("anvix-build-{i}"))
                .build_global()
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(anyhow::Error::msg)
}
