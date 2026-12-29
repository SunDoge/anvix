//! One local build worker per Linux workspace. An abstract socket disappears
//! with the worker, even after a crash. Only the owning uid can submit builds.
use super::*;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    net::*,
    process::geteuid,
    stdio::*,
};
use std::{
    io::{self, IoSlice, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    net::Shutdown,
    os::{
        fd::AsFd,
        linux::net::SocketAddrExt,
        unix::{
            fs::MetadataExt,
            net::{SocketAddr, UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    process::Stdio,
    time::Duration,
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(3 * 60 * 60);

type Outputs = Vec<(String, engine::Product)>;
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Request {
    frontend: Option<frontend::Language>,
    input: String,
    targets: Vec<String>,
    release: bool,
    native: bool,
    run: bool,
    cross: Option<Cross>,
    scope: affected::Scope,
}

// Each peer sends one message and closes its write half.
fn receive<T: serde::de::DeserializeOwned>(reader: impl Read, limit: u64) -> Result<T> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "oversized daemon message");
    cache::decode(&bytes)
}

fn address() -> Result<SocketAddr> {
    let dir = fs::metadata(".")?;
    let name = format!(
        "anvix-v1-{}-{}-{}",
        geteuid().as_raw(),
        dir.dev(),
        dir.ino()
    );
    Ok(SocketAddr::from_abstract_name(name)?)
}

// A worker never mutates process-wide environment variables between builds.
// Restart when the executable, cwd or client environment changes.
pub(crate) fn identity() -> Result<String> {
    let mut h = blake3::Hasher::new();
    h.update(b"postcard-ipc-v3");
    h.update(&scheduler::jobs().to_le_bytes());
    let exe = env::current_exe()?;
    h.update(&fingerprint::stamp(&exe.metadata()?));
    h.update(exe.as_os_str().as_encoded_bytes());
    h.update(&[0]);
    h.update(env::current_dir()?.as_os_str().as_encoded_bytes());
    for (k, v) in env::vars_os().collect::<BTreeMap<_, _>>() {
        h.update(&[0])
            .update(k.as_encoded_bytes())
            .update(b"=")
            .update(v.as_encoded_bytes());
    }
    Ok(h.finalize().to_string())
}

fn connect() -> Result<Option<(UnixStream, String)>> {
    let mut stream = match UnixStream::connect_addr(&address()?) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        sockopt::socket_peercred(&stream)?.uid == geteuid(),
        "unexpected daemon owner"
    );
    let mut id = [0; 64];
    stream.read_exact(&mut id)?;
    Ok(Some((stream, String::from_utf8(id.to_vec())?)))
}

fn stop(mut stream: UnixStream) -> Result<()> {
    stream.write_all(b"X")?;
    stream.read_exact(&mut [0])?;
    Ok(())
}

pub fn control(sub: cli::Daemon) -> Result<()> {
    if let Some((stream, _)) = connect()? {
        let pid = sockopt::socket_peercred(&stream)?.pid.as_raw_nonzero();
        if matches!(sub, cli::Daemon::Stop) {
            stop(stream)?;
            println!("stopped {pid}");
        } else {
            println!("running {pid}");
        }
    } else {
        println!("stopped");
    }
    Ok(())
}

fn worker() -> Result<UnixStream> {
    // Serialize startup and replacement, independently of the build lock.
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(".anvix/daemon.lock")?;
    lock.lock()?;
    let expected = identity()?;
    if let Some((stream, id)) = connect()? {
        if expected == id {
            return Ok(stream);
        }
        stop(stream)?;
    }
    // Signal readiness after binding instead of making the client sleep
    // for a fixed polling interval. Keep the startup lock through connect.
    let (mut ready, signal) = UnixStream::pair()?;
    ready.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut child = Command::new(env::current_exe()?)
        .arg("__daemon")
        .arg(scheduler::jobs().to_string())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(signal)))
        .stderr(Stdio::null())
        .spawn()?;
    if let Err(error) = ready.read_exact(&mut [0]) {
        if let Some(status) = child.try_wait()? {
            bail!("daemon exited during startup: {status}");
        }
        return Err(error).context("waiting for daemon startup");
    }
    let (stream, id) = connect()?.context("daemon exited before connection")?;
    ensure!(expected == id, "daemon environment changed during startup");
    Ok(stream)
}

pub fn request(
    targets: Vec<String>,
    release: bool,
    native: bool,
    run: bool,
    cross: Option<Cross>,
    scope: affected::Scope,
) -> Result<Outputs> {
    let mut stream = worker()?;
    // Transfer the client's actual streams, keeping tool diagnostics live and
    // separate from the JSON protocol, including when output is redirected.
    let (stdout, stderr) = (io::stdout(), io::stderr());
    let fds = [stdout.as_fd(), stderr.as_fd()];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut msg = SendAncillaryBuffer::new(&mut space);
    ensure!(
        msg.push(SendAncillaryMessage::ScmRights(&fds)),
        "cannot attach output streams"
    );
    sendmsg(
        &stream,
        &[IoSlice::new(b"B")],
        &mut msg,
        SendFlags::NOSIGNAL,
    )?;
    stream.write_all(&postcard::to_stdvec(&(
        progress::mode(),
        Request {
            frontend: frontend::preference()?,
            input: crate::input::json(),
            targets,
            release,
            native,
            run,
            cross,
            scope,
        },
    ))?)?;
    stream.shutdown(Shutdown::Write)?;
    let (result, counts): (Result<Outputs, String>, progress::Counts) =
        receive(stream, 256 * 1024 * 1024).context("lost daemon reply")?;
    progress::reset(progress::mode(), counts);
    result.map_err(anyhow::Error::msg)
}

#[derive(Default)]
struct Resident {
    changes: incremental::Workspace,
    graphs: std::collections::VecDeque<(Request, graph::Graph, incremental::Snapshot)>,
}

impl Resident {
    // A request owns at most one slot. Discard invalid graphs before reanalysis,
    // including when the replacement fails or its inputs are too recent to cache.
    fn promote(&mut self, req: &Request) -> bool {
        let Some(index) = self.graphs.iter().position(|(key, _, _)| key == req) else {
            return false;
        };
        let entry = self.graphs.remove(index).unwrap();
        if !entry.2.valid() {
            return false;
        }
        self.graphs.push_front(entry);
        true
    }
}

async fn build(
    engine: &mut engine::Engine,
    resident: &mut Resident,
    req: Request,
) -> Result<Outputs> {
    tracing::debug!(
        targets = req.targets.len(),
        release = req.release,
        "build request"
    );
    let session = trace::Session::start(
        if req.run { "run" } else { "build" },
        &req.targets,
        req.release,
        req.native,
        true,
        scheduler::jobs(),
    );
    let (_lock, _index) = workspace()?;
    if !resident.changes.same_layout(files::ignored) {
        resident.graphs.clear();
    }
    let mut next;
    let graph = if req.scope.since.is_none() && resident.promote(&req) {
        let _reuse = trace::span("phase", "graph reuse");
        let graph = &resident.graphs[0].1;
        trace::roots(&graph.roots);
        if let Some(c) = &req.cross {
            trace::platform(&c.backend_target(), c.zig);
        }
        graph
    } else {
        let _input = crate::input::enter(Some(&req.input));
        incremental::start_analysis();
        next = frontend::with_language(req.frontend, || {
            graph::Graph::selected(
                &req.targets,
                if req.run { "run" } else { "build" },
                req.cross.as_ref(),
                &req.scope,
                req.release,
            )
        })?;
        if req.native {
            next.direct_output()?;
        }
        if let Some(state) = incremental::finish_analysis()
            && req.scope.since.is_none()
        {
            resident.graphs.truncate(3);
            resident.graphs.push_front((req.clone(), next, state));
            &resident.graphs[0].1
        } else {
            &next
        }
    };
    if req.run {
        validate_run(graph)?;
    }
    let paths = engine.build(graph, req.release, false).await?;
    cache::report_reuse();
    let mut outputs = Vec::new();
    for (name, product) in graph.roots.iter().cloned().zip(paths) {
        let product = if req.run {
            product.for_run(&graph.nodes[&name].kind)?
        } else {
            product
        };
        outputs.push((name, product));
    }
    session.finish();
    Ok(outputs)
}

async fn handle(
    mut stream: UnixStream,
    id: &str,
    engine: &mut engine::Engine,
    resident: &mut Resident,
) -> Result<Option<UnixStream>> {
    ensure!(
        sockopt::socket_peercred(&stream)?.uid == geteuid(),
        "unexpected client"
    );
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.write_all(id.as_bytes())?;
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut msg = RecvAncillaryBuffer::new(&mut space);
    let mut op = [0];
    recvmsg(
        &stream,
        &mut [IoSliceMut::new(&mut op)],
        &mut msg,
        RecvFlags::CMSG_CLOEXEC,
    )?;
    if op == *b"X" {
        return Ok(Some(stream));
    }
    if op != *b"B" {
        return Ok(None);
    }
    let Some(RecvAncillaryMessage::ScmRights(mut fds)) = msg.drain().next() else {
        bail!("missing streams")
    };
    let out = fds.next().context("missing stdout")?;
    let err = fds.next().context("missing stderr")?;
    let (mode, req): (progress::Mode, Request) = receive(&stream, 4 * 1024 * 1024)?;
    let null = fs::File::options().write(true).open("/dev/null")?;
    dup2_stdout(out)?;
    dup2_stderr(err)?;
    progress::reset(mode, Default::default());
    let result = build(engine, resident, req)
        .await
        .map_err(|e| format!("{e:#}"));
    let _ = io::stdout().flush();
    dup2_stdout(&null)?;
    dup2_stderr(&null)?;
    stream.write_all(&postcard::to_stdvec(&(result, progress::counts()))?)?;
    Ok(None)
}

pub async fn serve() -> Result<()> {
    let listener = UnixListener::bind_addr(&address()?)?;
    let id = identity()?;
    fingerprint::enable_memory_index();
    let mut engine = engine::Engine::new().await;
    let timeout = Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    let mut resident = Resident::default();
    io::stdout().write_all(b"R")?;
    io::stdout().flush()?;
    dup2_stdout(fs::File::options().write(true).open("/dev/null")?)?;
    let mut idle = Instant::now();
    loop {
        if poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&timeout))? == 0 {
            // Temporary workspaces often disappear immediately after a build.
            if idle.elapsed() >= IDLE_TIMEOUT || fs::metadata(".")?.nlink() == 0 {
                break;
            }
            continue;
        }
        let (stream, _) = listener.accept()?;
        if let Ok(Some(mut stream)) = handle(stream, &id, &mut engine, &mut resident).await {
            drop(listener);
            stream.write_all(b"X")?;
            break;
        }
        idle = Instant::now();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_must_be_complete_and_within_limit() {
        let bytes = postcard::to_stdvec("ok").unwrap();
        assert_eq!(receive::<String>(&bytes[..], 3).unwrap(), "ok");
        assert!(receive::<String>(&bytes[..], 2).is_err());
        assert!(receive::<String>(&bytes[..2], 3).is_err());
        assert!(receive::<String>(&[1, b'a', b'b'][..], 3).is_err());
    }
}
