//! Tokio polls the graph. Ready actions and nested parallel iterators use
//! one Rayon pool. A jobserver shares leaf process slots with Cargo and Make.
use super::*;
use std::sync::OnceLock;

static JOBS: OnceLock<usize> = OnceLock::new();
static SERVER: OnceLock<jobserver::Client> = OnceLock::new();

pub fn select(requested: Option<usize>) -> Result<()> {
    let count = if let Some(value) = requested {
        value
    } else if let Some(value) = env::var_os("ANVIX_JOBS") {
        value
            .to_string_lossy()
            .parse()
            .context("invalid ANVIX_JOBS")?
    } else {
        std::thread::available_parallelism().map_or(1, usize::from)
    };
    ensure!(
        (1..=rayon::max_num_threads()).contains(&count),
        "jobs must be between 1 and {}",
        rayon::max_num_threads()
    );
    JOBS.set(count)
        .map_err(|_| anyhow::anyhow!("jobs already configured"))
}

pub fn jobs() -> usize {
    JOBS.get().copied().unwrap_or_default()
}

pub fn runtime() -> Result<tokio::runtime::Runtime> {
    let count = jobs();
    tracing::debug!(jobs = count, "starting build workers");
    let server = jobserver::Client::new(count)?;
    rayon::ThreadPoolBuilder::new()
        .num_threads(count)
        .thread_name(|i| format!("anvix-build-{i}"))
        .build_global()?;
    SERVER
        .set(server)
        .map_err(|_| anyhow::anyhow!("scheduler already initialized"))?;
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

// Catch action panics on the worker so a failed task cannot abort the daemon.
pub async fn dispatch<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (send, recv) = tokio::sync::oneshot::channel();
    let queued = trace::span("scheduler", "ready queue");
    // A synchronous action can poll async storage on this worker while
    // the main runtime continues driving sockets and timers.
    let runtime = tokio::runtime::Handle::current();
    rayon::spawn_fifo(move || {
        let _context = runtime.enter();
        drop(queued);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task))
            .map_err(|err| {
                let msg = err
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| err.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                anyhow::anyhow!("build action panicked: {msg}")
            })
            .and_then(|r| r);
        let _ = send.send(result);
    });
    recv.await.context("build worker stopped")?
}

// Only leaf commands take a token. A C++ target waiting on par_iter must
// never hold one, otherwise even a single translation unit deadlocks at -j1.
pub fn command(cmd: &mut Command) -> Result<Vec<jobserver::Acquired>> {
    let server = SERVER.get().context("scheduler not initialized")?;
    let _wait = trace::span("scheduler", "process slot");
    let mut slots = vec![server.acquire()?];
    match Path::new(cmd.get_program())
        .file_stem()
        .and_then(|s| s.to_str())
    {
        Some("cargo" | "cargo-zigbuild") => server.configure(cmd),
        Some("make" | "gmake") => server.configure_make(cmd),
        Some("go")
            if env::var_os("GOMAXPROCS").is_none()
                && !cmd.get_envs().any(|(k, _)| k == "GOMAXPROCS") =>
        {
            // Go cannot return tokens dynamically. Borrow only idle ones,
            // never block a second time while holding the first token.
            while slots.len() < jobs() {
                match server.try_acquire() {
                    Ok(Some(slot)) => slots.push(slot),
                    Ok(None) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Unsupported => break,
                    Err(e) => return Err(e.into()),
                }
            }
            cmd.env("GOMAXPROCS", slots.len().to_string());
        }
        _ => {}
    }
    Ok(slots)
}
