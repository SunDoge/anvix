//! A deployment is a build target with an explicit, uncached activation step.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{self, BufRead, Read, Write},
    process::Stdio,
};

pub const TOOL: &str = "anvix:systemd-deploy";

#[derive(Clone, Copy)]
pub enum Action {
    Deploy,
    Rollback,
    Status,
    Logs { follow: bool, lines: u32 },
    Start,
    Stop,
    Restart,
    History,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Deploy => "deploy",
            Self::Rollback => "rollback",
            Self::Status => "status",
            Self::Logs { .. } => "logs",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::History => "history",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spec {
    directory: String,
    scope: String,
    enable: bool,
    paths: Vec<String>,
    retain: Option<u32>,
    health_check: Option<Health>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    port: u16,
    path: Option<String>,
    attempts: Option<u8>,
}

pub fn spec(rule: &graph::Rule) -> Result<Spec> {
    let graph::Kind::Genrule {
        args, out, tool, ..
    } = &rule.kind
    else {
        bail!("expected a deployment")
    };
    ensure!(
        tool.as_ref() == TOOL && rule.artifact_deps().len() == 1,
        "expected one binary"
    );
    let args = args.strings();
    let [_, json] = args.as_ref() else {
        bail!("invalid systemd deployment")
    };
    let s: Spec = serde_json::from_str(json)?;
    ensure!(
        matches!(s.scope.as_str(), "system" | "user"),
        "invalid service scope"
    );
    ensure!(
        out.strip_suffix(".service")
            .is_some_and(|id| graph::valid(id) && !id.starts_with(['-', '.']) && id.len() <= 247),
        "invalid deployment unit name"
    );
    ensure!(
        s.directory
            .strip_prefix('/')
            .is_some_and(|path| path.split('/').all(graph::valid)),
        "expected a dedicated absolute deployment directory"
    );
    ensure!(
        s.retain.is_none_or(|n| n >= 2),
        "retain must keep at least two releases"
    );
    ensure!(
        s.paths.len() == rule.srcs.len(),
        "invalid deployment file mapping"
    );
    let mut destinations = BTreeSet::from(["app", "policy", out.as_ref()]);
    for path in &s.paths {
        safe(path)?;
        ensure!(
            path != "-"
                && !path.contains(['\\', ':'])
                && !path.chars().any(char::is_control)
                && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
                && destinations.insert(path),
            "invalid or reserved deployment path: {path}"
        );
    }
    for path in &s.paths {
        for (i, _) in path.match_indices('/') {
            ensure!(
                !destinations.contains(&path[..i]),
                "conflicting deployment path: {path}"
            );
        }
    }
    if let Some(h) = &s.health_check {
        ensure!(
            h.port != 0 && (1..=60).contains(&h.attempts.unwrap_or(10)),
            "expected health port 1-65535 and attempts 1-60"
        );
        if let Some(path) = &h.path {
            ensure!(
                path.starts_with('/')
                    && path
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c)),
                "invalid health check path"
            );
        }
    }
    Ok(s)
}

// Store immutable public assets beside the unit, with identical inputs
// and cache invalidation on both the local and remote build paths.
pub fn stage(json: &str, sources: &[String], pkg: &Path, dir: &Path) -> Result<()> {
    let spec: Spec = serde_json::from_str(json)?;
    ensure!(
        sources.len() == spec.paths.len(),
        "expected one source per deployment file"
    );
    for (name, source) in spec.paths.iter().zip(sources) {
        let src = pkg.join(source);
        ensure!(
            src.symlink_metadata()?.is_file(),
            "deployment asset must be a regular file: {source}"
        );
        let dest = dir.join("assets").join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(src, dest)?;
    }
    Ok(())
}

struct Job {
    label: String,
    unit: String,
    spec: Spec,
    binary: String,
}

impl Job {
    fn check(&self) -> (String, u8) {
        match &self.spec.health_check {
            Some(h) => (
                format!(
                    "http://127.0.0.1:{}{}",
                    h.port,
                    h.path.as_deref().unwrap_or("/")
                ),
                h.attempts.unwrap_or(10),
            ),
            None => ("-".into(), 1),
        }
    }

    fn policy(&self) -> String {
        let (url, attempts) = self.check();
        format!("{} {attempts} {url}\n", self.spec.enable)
    }

    fn files<'a>(&'a self, unit: &Path, binary: &Path) -> Vec<(&'a str, PathBuf)> {
        let mut files = vec![
            ("app", binary.to_owned()),
            (self.unit.as_str(), unit.to_owned()),
        ];
        let root = unit.parent().unwrap().join("assets");
        let mut assets = self
            .spec
            .paths
            .iter()
            .map(|s| (s.as_str(), root.join(s)))
            .collect::<Vec<_>>();
        assets.sort_unstable_by_key(|(name, _)| *name);
        files.extend(assets);
        files
    }

    // Match the GNU sha256sum manifest on the receiver. The digest covers
    // the executable, rendered unit and version-specific health policy.
    fn version(&self, unit: &Path, binary: &Path) -> Result<String> {
        let mut manifest = String::new();
        let mut buffer = [0_u8; 65536];
        for (name, path) in self.files(unit, binary) {
            let mut file = fs::File::open(&path)?;
            ensure!(
                file.metadata()?.is_file(),
                "expected a file at {}",
                path.display()
            );
            let mut hash = Sha256::new();
            loop {
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            manifest.push_str(&format!("{}  {name}\n", hex::encode(hash.finalize())));
        }
        manifest.push_str(&format!(
            "{}  policy\n",
            hex::encode(Sha256::digest(self.policy()))
        ));
        Ok(hex::encode(Sha256::digest(manifest)))
    }

    fn send(
        &self,
        action: Action,
        host: Option<&str>,
        payload: Option<(&Path, &Path)>,
    ) -> Result<()> {
        // OpenSSH passes a single command through the remote login shell. Quote
        // the fixed receiver and every argument separately. No project scripts
        // or environment files are installed on the destination.
        let version = payload
            .map(|(unit, binary)| self.version(unit, binary))
            .transpose()?;
        let (follow, lines) = match action {
            Action::Logs { follow, lines } => (follow, lines),
            _ => (false, 0),
        };
        let arguments = [
            include_str!("deploy.sh"),
            "anvix",
            &self.spec.directory,
            &self.unit,
            &self.spec.scope,
            version.as_deref().unwrap_or(action.name()),
            &self.spec.retain.unwrap_or(0).to_string(),
            &lines.to_string(),
            if follow { "yes" } else { "no" },
        ];
        let mut command = if let Some(host) = host {
            let mut remote = String::from("bash -c");
            for arg in arguments {
                remote.push_str(" '");
                remote.push_str(&arg.replace('\'', "'\\''"));
                remote.push('\'');
            }
            let mut ssh = Command::new("ssh");
            ssh.args(["-T", "-o", "BatchMode=yes", "--", host, &remote]);
            ssh
        } else {
            let mut bash = Command::new("bash");
            bash.arg("-c").args(arguments);
            bash
        };
        // Journal output is arbitrary data, never part of the upload handshake.
        if payload.is_none() {
            return invoke(command.stdin(Stdio::null()));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("starting deployment transport")?;
        // The receiver requests a stream only for missing releases. Keep the
        // directory locked on the same SSH connection through activation.
        let sent = (|| -> Result<()> {
            let mut stdin = child.stdin.take();
            let stdout = io::BufReader::new(child.stdout.take().unwrap());
            for line in stdout.lines() {
                let line = line?;
                if line == "anvix:upload" {
                    let (unit, binary) = payload.context("unexpected upload request")?;
                    self.stream(
                        stdin.take().context("duplicate upload request")?,
                        unit,
                        binary,
                    )?;
                } else {
                    println!("{line}");
                }
            }
            Ok(())
        })();
        let status = child.wait()?;
        ensure!(status.success(), "deployment receiver exited with {status}");
        sent
    }

    fn stream(&self, writer: impl Write, unit: &Path, binary: &Path) -> Result<()> {
        let mut tar = tar::Builder::new(io::BufWriter::new(writer));
        // Never unpack arbitrary paths, links or the rest of a cached output tree.
        for (name, path) in self.files(unit, binary) {
            let mut file = fs::File::open(&path)?;
            ensure!(
                file.metadata()?.is_file(),
                "expected a file at {}",
                path.display()
            );
            tar.append_file(name, &mut file)?;
        }
        let policy = self.policy();
        let mut header = tar::Header::new_gnu();
        header.set_size(policy.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, "policy", policy.as_bytes())?;
        tar.into_inner()?.flush()?;
        Ok(())
    }
}

pub fn execute(options: cli::Service, action: Action) -> Result<()> {
    let _input = options.analysis.selection.configure(false)?;
    let cli::Service {
        local,
        host,
        dry_run,
        analysis: cli::Analysis { selection, cross },
    } = options;
    ensure!(
        local != host.is_some(),
        "choose --local or --host <ssh-destination>"
    );
    if let Some(h) = &host {
        ensure!(
            !h.is_empty()
                && !h.starts_with('-')
                && !h.chars().any(|c| c.is_control() || c.is_whitespace()),
            "invalid SSH destination"
        );
    }
    ensure!(
        !local || cfg!(target_os = "linux") || dry_run,
        "local deployment requires Linux"
    );
    let release = selection.release || !selection.debug;
    scheduler::select(selection.jobs)?;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".to_string())),
    };
    let cross = cross
        .target
        .as_deref()
        .map(|t| Cross::new(t, cross.zig, cross.glibc.as_deref()))
        .transpose()?;
    ensure!(
        cross.as_ref().is_none_or(|c| c.target.contains("-linux-")),
        "deployment requires one Linux target"
    );
    let mut targets = selection.targets;
    if targets
        .first()
        .is_some_and(|s| !s.starts_with(':') && !s.starts_with("//") && Path::new(s).is_dir())
    {
        env::set_current_dir(targets.remove(0))?;
    }
    ensure!(!targets.is_empty(), "specify a deployment label or :all");
    for name in &mut targets {
        if graph::valid(name) {
            *name = format!(":{name}");
        }
    }
    fs::create_dir_all(".anvix")?;
    let (_lock, _index) = workspace()?;
    let build = matches!(action, Action::Deploy) && !dry_run;
    let session = trace::Session::start(
        action.name(),
        &targets,
        release,
        false,
        false,
        scheduler::jobs(),
    );
    let mut graph = graph::Graph::selected(
        &targets,
        if build { "deploy" } else { "rollback" },
        cross.as_ref(),
        &scope,
        release,
    )?;
    let mut units = BTreeSet::new();
    let mut dirs = BTreeSet::<PathBuf>::new();
    let mut jobs = vec![];
    for name in &graph.roots {
        let rule = &graph.nodes[graph.actual(name)];
        let spec = spec(rule)?;
        let graph::Kind::Genrule { out, .. } = &rule.kind else {
            unreachable!()
        };
        ensure!(
            units.insert((spec.scope.clone(), out.clone())),
            "duplicate unit {out}"
        );
        ensure!(
            !dirs.iter().any(|dir| dir.starts_with(&spec.directory)
                || Path::new(&spec.directory).starts_with(dir)),
            "overlapping deployment directory {}",
            spec.directory
        );
        dirs.insert(spec.directory.clone().into());
        let binary = graph.actual(&rule.deps[0]);
        ensure!(
            matches!(
                &graph.nodes[binary].kind,
                graph::Kind::Genrule { .. }
                    | graph::Kind::CargoBinary(_)
                    | graph::Kind::CcBinary(_)
                    | graph::Kind::ToolBuild {
                        executable: true,
                        ..
                    }
            ),
            "expected a single executable artifact for {binary}"
        );
        jobs.push(Job {
            label: name.clone(),
            unit: out.to_string(),
            binary: binary.to_owned(),
            spec,
        });
    }
    ensure!(
        !matches!(action, Action::Logs { follow: true, .. }) || jobs.len() == 1,
        "logs --follow requires exactly one deployment"
    );
    let products = if build {
        graph.roots.extend(jobs.iter().map(|j| j.binary.clone()));
        scheduler::runtime()?.block_on(async {
            engine::Engine::new()
                .await
                .build(&graph, release, false)
                .await
        })?
    } else {
        vec![]
    };
    // Release SQLite state before waiting for a remote machine.
    drop(_index);
    if !build {
        drop(_lock);
    }
    for (i, job) in jobs.iter().enumerate() {
        println!(
            "{}{} {} -> {} {} {} ({})",
            if dry_run { "plan " } else { "" },
            action.name(),
            job.label,
            host.as_deref().unwrap_or("local"),
            job.spec.scope,
            job.unit,
            job.spec.directory
        );
        if dry_run && matches!(action, Action::Deploy) {
            println!(
                "  binary {} -> {}/current/app",
                job.binary, job.spec.directory
            );
            for path in &job.spec.paths {
                println!("  file {}/current/{path}", job.spec.directory);
            }
            let (url, attempts) = job.check();
            println!(
                "  enable={} health={url} attempts={attempts}",
                job.spec.enable
            );
        }
        if !dry_run {
            let payload = build.then(|| {
                (
                    products[i].path.as_path(),
                    products[i + jobs.len()].path.as_path(),
                )
            });
            let _activate = trace::span(action.name(), &job.unit);
            job.send(action, host.as_deref(), payload)
                .with_context(|| format!("{} {}", action.name(), job.unit))?;
        }
    }
    session.finish();
    Ok(())
}
