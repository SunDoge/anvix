mod cargo;
mod cc;
mod daemon;
mod engine;
mod files;
mod frontend;
mod graph;
mod projects;
mod toolchain;
mod trace;
mod uv;
use anyhow::{Context as _, Result, bail, ensure};
use rquickjs::{
    CatchResultExt, Context, Module, Runtime,
    loader::{BuiltinLoader, BuiltinResolver},
};
use serde::{Deserialize, Serialize};
mod cache;
mod fingerprint;
use cache::action;
use fingerprint::hash;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Component, Path, PathBuf},
    process::Command,
    time::Instant,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    bin: String,
    cpp: Vec<Cpp>,
    #[serde(default)]
    assets: BTreeMap<String, Asset>,
}
#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    Hash,
    allocative::Allocative,
    pagable::Pagable,
    Serialize,
    Deserialize,
)]
#[serde(deny_unknown_fields)]
struct Cpp {
    src: String,
    #[serde(default)]
    flags: Vec<String>,
}
#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    Hash,
    allocative::Allocative,
    pagable::Pagable,
    Serialize,
    Deserialize,
)]
#[serde(untagged, deny_unknown_fields)]
enum Asset {
    File {
        file: String,
    },
    Gen {
        tool: String,
        inputs: Vec<String>,
        args: Vec<String>,
        output: String,
    },
}

fn key(x: impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(&x)?).to_string())
}
fn tree(p: &Path) -> Result<BTreeMap<PathBuf, String>> {
    let mut map = BTreeMap::new();
    for ent in fs::read_dir(p)? {
        let path = ent?.path();
        if path.is_dir() {
            map.extend(tree(&path)?)
        } else {
            map.insert(path.clone(), hash(&path)?);
        }
    }
    Ok(map)
}
fn safe(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && Path::new(s)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "expected project-relative path: {s}"
    );
    Ok(())
}
fn find(tool: &str) -> Result<PathBuf> {
    for p in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let exe = p.join(tool);
        if exe.is_file() {
            return Ok(std::path::absolute(exe)?);
        }
    }
    bail!("missing tool {tool} on PATH")
}
fn run(cmd: &mut Command) -> Result<()> {
    let _process = trace::span("process", "tool");
    let status = cmd.status().with_context(|| format!("starting {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} exited with {status}");
    Ok(())
}
fn cpp(c: &Cpp) -> Result<PathBuf> {
    safe(&c.src)?;
    let exe = find("g++")?;
    // Preprocess on each build to include transitive headers, including new shadowing files.
    let pp = Command::new(&exe)
        .args(&c.flags)
        .arg("-E")
        .arg(&c.src)
        .stderr(std::process::Stdio::inherit())
        .output()?;
    ensure!(pp.status.success(), "preprocess failed for {}", c.src);
    let id = key((
        "cpp-v1",
        c,
        hash(&exe)?,
        blake3::hash(&pp.stdout).to_string(),
    ))?;
    action(&c.src, &id, "native.o", |dir| {
        let src = dir.join("unit.ii");
        fs::write(&src, pp.stdout)?;
        run(Command::new(exe)
            .args(&c.flags)
            .arg("-c")
            .arg(&src)
            .arg("-o")
            .arg(dir.join("native.o")))?;
        fs::remove_file(src)?;
        Ok(())
    })
}
fn asset(a: &Asset, ts: &Path) -> Result<PathBuf> {
    match a {
        Asset::File { file } => {
            safe(file)?;
            let p = Path::new(file);
            cache::snapshot_file(file, p, "asset")
        }
        Asset::Gen {
            tool,
            inputs,
            args,
            output,
        } => {
            safe(output)?;
            let exe = if tool == "tsrs" {
                ts.to_owned()
            } else {
                find(tool)?
            };
            let hashes = inputs
                .iter()
                .map(|s| {
                    safe(s)?;
                    hash(Path::new(s))
                })
                .collect::<Result<Vec<_>>>()?;
            let id = key((
                "tool-v1",
                a,
                hashes,
                if tool == "tsrs" {
                    toolchain::fingerprint(&exe)?
                } else {
                    hash(&exe)?
                },
                env::var("ANVIX_CACHE_SALT").ok(),
            ))?;
            action(
                if tool == "tsrs" { output } else { tool },
                &id,
                output,
                |dir| {
                    let dir = dir.canonicalize()?;
                    let dest = dir.join(output);
                    run(Command::new(exe).args(args.iter().map(|s| {
                        s.replace("{out}", &dest.to_string_lossy())
                            .replace("{dir}", &dir.to_string_lossy())
                    })))
                },
            )
        }
    }
}
fn init_graph(script: &str) -> Result<()> {
    let mut config: serde_json::Value = serde_json::from_str(include_str!("../template.json"))?;
    config["include"] = serde_json::json!(["BUILD.ts", "rules.ts", "rules/**/*.ts"]);
    config["compilerOptions"]["noEmit"] = true.into();
    create_files([
        ("BUILD.ts", script),
        ("rules.ts", include_str!("../rules.ts")),
        ("tsconfig.json", &serde_json::to_string_pretty(&config)?),
    ])
}
fn init() -> Result<()> {
    if projects::implicit(Path::new(".")) {
        return init_graph(&projects::script(Path::new("."))?);
    }
    if uv::implicit(Path::new(".")) {
        return init_graph("uv_workspace();\n");
    }
    if !Path::new("Cargo.toml").exists() {
        let name = env::current_dir()?
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| graph::valid(s) && *s != "all")
            .unwrap_or("app")
            .to_owned();
        let empty = fs::read_dir(".")?.next().is_none();
        let script = format!(
            r#"cc_binary({{
  name: "{name}",
  srcs: glob(["**/*.c", "**/*.cc", "**/*.cpp", "**/*.cxx"]),
}});
"#
        );
        init_graph(&script)?;
        if empty {
            fs::write(
                "main.cpp",
                "#include <iostream>\nint main() { std::cout << \"Hello from Anvix\\n\"; }\n",
            )?;
        }
        return Ok(());
    }
    let meta = cargo::metadata(Path::new("Cargo.toml"), false)?;
    let packages = meta.workspace_packages();
    let bins = packages
        .iter()
        .flat_map(|p| &p.targets)
        .filter(|t| t.is_bin())
        .collect::<Vec<_>>();
    if packages.len() != 1
        || bins.len() != 1
        || packages[0].manifest_path.as_std_path() != Path::new("Cargo.toml").canonicalize()?
    {
        return init_graph("cargo_workspace();\n");
    }
    let script = format!(
        "build({{\n  bin: {},\n  cpp: [],\n  assets: {{}}\n}});\n",
        serde_json::to_string(&bins[0].name)?
    );
    let files = [
        ("build.ts", script.as_str()),
        ("anvix.d.ts", include_str!("../sdk.d.ts")),
        ("tsconfig.json", include_str!("../template.json")),
    ];
    create_files(files)
}
fn create_files(files: [(&str, &str); 3]) -> Result<()> {
    for (path, _) in files {
        ensure!(!Path::new(path).exists(), "refusing to overwrite {path}");
    }
    for (path, body) in files {
        use std::io::Write;
        fs::File::create_new(path)?.write_all(body.as_bytes())?;
    }
    println!(
        "Created {}, {} and {}. Add .anvix/ to .gitignore.",
        files[0].0, files[1].0, files[2].0
    );
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1).peekable();
    let op = args.next().unwrap_or_default();
    if op == "trace" {
        return trace::cli(args.collect());
    }
    if op == "__daemon" {
        return daemon::serve().await;
    }
    if op == "daemon" {
        let sub = args.next().unwrap_or_default();
        ensure!(args.next().is_none(), "usage: anvix daemon status|stop");
        return daemon::control(&sub);
    }
    if matches!(op.as_str(), "-V" | "--version" | "version") {
        println!("anvix {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if matches!(op.as_str(), "-h" | "--help" | "help") {
        println!(
            "anvix init|clean|check|plan|query|build|test|run|watch|compdb [project-directory] [--debug|--release] [target ...] [-- args...]\nanvix build|run [--cargo-native] [--daemon] [target]\nanvix trace [list|show [id]|json [id]|diff [before after]]\nanvix daemon status|stop\nanvix bundle <new-directory>\nanvix toolchains [--json]"
        );
        return Ok(());
    }
    if op == "toolchains" {
        let json = args.next_if(|a| a == "--json").is_some();
        ensure!(args.next().is_none(), "usage: anvix toolchains [--json]");
        return toolchain::list(json);
    }
    if op == "bundle" {
        let dest = args.next().context("usage: anvix bundle <new-directory>")?;
        ensure!(args.next().is_none(), "usage: anvix bundle <new-directory>");
        return toolchain::bundle(Path::new(&dest), &toolchain::compiler()?);
    }
    if op == "init" {
        let dir = args.next().unwrap_or_else(|| ".".into());
        ensure!(args.next().is_none(), "usage: anvix init [directory]");
        env::set_current_dir(dir)?;
        ensure!(
            !Path::new("BUILD.ts").exists() && !Path::new("build.ts").exists(),
            "refusing to overwrite existing build script"
        );
        return init();
    }
    ensure!(
        matches!(
            op.as_str(),
            "plan" | "build" | "run" | "query" | "test" | "watch" | "check" | "compdb" | "clean"
        ),
        "usage: anvix bundle|init|check|plan|query|build|test|run|watch [project-directory] [//package:target ...] [-- args...]"
    );
    if args.peek().is_some_and(|s| {
        !s.starts_with("//")
            && !s.starts_with(':')
            && !s.starts_with("--")
            && Path::new(s).is_dir()
            && (op == "clean"
                || !Path::new("BUILD.ts").is_file()
                || projects::implicit(Path::new(s))
                || ["BUILD.ts", "build.ts", "Cargo.toml", "pyproject.toml"]
                    .iter()
                    .any(|f| Path::new(s).join(f).is_file()))
    }) {
        env::set_current_dir(args.next().unwrap())?;
    }
    if op == "clean" {
        ensure!(args.peek().is_none(), "usage: anvix clean [directory]");
        return clean();
    }
    let implicit = cargo::implicit(Path::new(".")) || uv::implicit(Path::new("."));
    fs::create_dir_all(".anvix")?;
    if implicit
        || projects::implicit(Path::new("."))
        || Path::new("BUILD.ts").is_file()
        || args
            .peek()
            .is_some_and(|s| s.starts_with("//") || s.starts_with(':'))
    {
        let mut targets = vec![];
        let mut release = true;
        let mut native = false;
        let mut resident = false;
        while let Some(s) = args.next_if(|s| s != "--") {
            match s.as_str() {
                "--cargo-native" => native = true,
                "--daemon" => resident = true,
                "--debug" => release = false,
                "--release" => release = true,
                _ if s.starts_with("//") || s.starts_with(':') => targets.push(s),
                _ if graph::valid(&s) => targets.push(format!(":{s}")),
                _ => bail!("expected a target or -- before program arguments: {s}"),
            }
        }
        if targets.is_empty() && op == "check" {
            targets.push("//...".into());
        }
        args.next_if(|s| s == "--");
        ensure!(
            op == "run" || args.peek().is_none(),
            "expected target labels"
        );
        if native || resident {
            ensure!(
                matches!(op.as_str(), "build" | "run"),
                "--cargo-native and --daemon support build and run"
            );
        }
        if resident {
            let outputs = daemon::request(targets, release, native, op == "run")?;
            if op == "run" {
                run(Command::new(&outputs[0].1).args(args))?;
            } else {
                for (name, path) in outputs {
                    println!("{name} {}", path.display());
                }
            }
            return Ok(());
        }
        if op == "watch" {
            let (ts, lock, _index) = workspace()?;
            let engine = engine::Engine::new().await;
            return watch(&engine, &ts, &targets, &lock, release).await;
        }
        let session = trace::Session::start(&op, &targets, release, native, false);
        let (ts, lock, index) = workspace()?;
        let mut graph = graph::Graph::load(&ts, &targets, &op)?;
        if native {
            graph.direct_output()?;
        }
        match op.as_str() {
            "plan" => {
                println!("{}", serde_json::to_string_pretty(&graph)?);
                session.finish();
                return Ok(());
            }
            "query" => {
                for name in graph.nodes.keys() {
                    println!("{name}");
                }
                session.finish();
                return Ok(());
            }
            "check" => {
                session.finish();
                return Ok(());
            }
            "run" => {
                ensure!(graph.roots.len() == 1, "run requires exactly one target");
                ensure!(
                    !matches!(
                        graph.nodes[&graph.roots[0]].kind,
                        graph::Kind::CommandTest { .. }
                            | graph::Kind::CargoTest(_)
                            | graph::Kind::CargoLibrary(_)
                            | graph::Kind::UvTest(_)
                            | graph::Kind::UvWheel(_)
                            | graph::Kind::ToolBuild {
                                executable: false,
                                ..
                            }
                            | graph::Kind::UvSync(_)
                            | graph::Kind::CcLibrary(_)
                            | graph::Kind::CcShared(_)
                    ),
                    "run requires an executable target"
                );
            }
            _ => (),
        }
        let paths = engine::Engine::new()
            .await
            .build(&graph, release, &ts, op == "compdb")
            .await?;
        if op == "build" {
            for (name, path) in graph.roots.iter().zip(&paths) {
                println!("{name} {}", path.path.display());
            }
        }
        drop(index);
        drop(lock);
        if op == "test" {
            for (name, path) in graph.roots.iter().zip(&paths) {
                let _test = trace::span("test", name);
                path.invoke(name, std::iter::empty())?;
                println!("PASS {name}");
            }
        }
        session.finish();
        if op == "run" {
            match &graph.nodes[&graph.roots[0]].kind {
                graph::Kind::UvRun(_) | graph::Kind::CommandRun { .. } => {
                    paths[0].invoke(&graph.roots[0], args)?
                }
                graph::Kind::ToolBuild {
                    launcher,
                    out: Some(out),
                    ..
                } if !launcher.is_empty() => {
                    let path = &paths[0].path;
                    let dir = path
                        .ancestors()
                        .nth(Path::new(out).components().count())
                        .context("missing artifact root")?;
                    let params = launcher[1..].iter().map(|s| {
                        s.replace("{dir}", &dir.to_string_lossy())
                            .replace("{out}", &path.to_string_lossy())
                    });
                    run(Command::new(&launcher[0])
                        .current_dir(Path::new(".").join(graph::package(&graph.roots[0])))
                        .args(params)
                        .args(args))?;
                }
                _ => run(Command::new(&paths[0].path).args(args))?,
            }
        }
        return Ok(());
    }
    ensure!(
        matches!(op.as_str(), "check" | "plan" | "build" | "run"),
        "{op} requires BUILD.ts"
    );
    ensure!(
        args.peek().is_none() || op == "run",
        "expected an existing project directory"
    );
    let session = trace::Session::start(&op, &[], false, false, false);
    let (ts, lock, index) = workspace()?;
    let project = frontend::plan(&ts)?;
    if op == "check" {
        session.finish();
        return Ok(());
    }
    if op == "plan" {
        println!("{}", serde_json::to_string_pretty(&project)?);
        session.finish();
        return Ok(());
    }
    let mut cargo = Command::new("cargo");
    cargo.args([
        "rustc",
        "--bin",
        &project.bin,
        "--message-format=json-render-diagnostics",
        "--",
    ]);
    for name in project.assets.keys() {
        ensure!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'),
            "bad asset key {name}"
        );
    }
    let inputs = engine::cargo_inputs(&project, &ts).await?;
    let (objects, assets) = inputs.split_at(project.cpp.len());
    for object in objects {
        cargo
            .arg("-C")
            .arg(format!("link-arg={}", object.display()));
    }
    if !project.cpp.is_empty() {
        cargo.arg("-C").arg("link-arg=-lstdc++");
    }
    for (name, path) in project.assets.keys().zip(assets) {
        cargo.env(name, path);
    }
    let exe = cargo::artifact(&mut cargo, None, Some(&project.bin))?;
    session.finish();
    drop(index);
    drop(lock);
    if op == "run" {
        run(Command::new(exe).args(args))?
    }
    Ok(())
}

fn workspace() -> Result<(PathBuf, fs::File, fingerprint::Index)> {
    let ts = if cargo::implicit(Path::new(".")) || uv::implicit(Path::new(".")) {
        PathBuf::new()
    } else {
        toolchain::compiler()?
    };
    let lock = fs::File::create(".anvix/lock")?;
    {
        let _wait = trace::span("phase", "workspace lock");
        lock.lock()?;
    }
    fingerprint::begin(&lock)?;
    Ok((ts, lock, fingerprint::Index::open()?))
}

async fn watch(
    engine: &engine::Engine,
    ts: &Path,
    targets: &[String],
    lock: &fs::File,
    release: bool,
) -> Result<()> {
    use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    use std::{sync::mpsc, time::Duration};
    // Subscribe before compiling so an edit during a build queues another pass.
    // Coalesce bursts into one signal without an unbounded event backlog.
    let root = env::current_dir()?;
    let base = root.clone();
    let (send, events) = mpsc::sync_channel(1);
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            match event {
                Ok(event) if event.need_rescan() => (),
                Ok(event) => {
                    if matches!(event.kind, EventKind::Access(_))
                        || !event.paths.iter().any(|p| {
                            let rel = p.strip_prefix(&base).unwrap_or(p);
                            !files::ignored(rel)
                        })
                    {
                        return;
                    }
                }
                Err(e) => eprintln!("watch error: {e}"),
            }
            let _ = send.try_send(());
        },
        Config::default().with_follow_symlinks(false),
    )?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    loop {
        let attempt = async {
            let session = trace::Session::start("watch", targets, release, false, false);
            let graph = graph::Graph::load(ts, targets, "watch")?;
            let paths = engine.build(&graph, release, ts, false).await?;
            for (name, path) in graph.roots.iter().zip(paths) {
                println!("{name} {}", path.path.display());
            }
            session.finish();
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = attempt {
            eprintln!("Error: {e:#}");
        }
        lock.unlock()?;
        eprintln!(" WATCH  waiting for changes");
        events.recv()?;
        std::thread::sleep(Duration::from_millis(35));
        let _ = events.try_recv();
        lock.lock()?;
        fingerprint::begin(lock)?;
    }
}

// Leave Cargo's target directory, the running CLI and unrelated user files alone.
fn clean() -> Result<()> {
    let base = Path::new(".anvix");
    if !base.exists() {
        return Ok(());
    }
    ensure!(!base.is_symlink(), "refusing to clean symlinked .anvix");
    let lock = fs::File::create(base.join("lock"))?;
    lock.lock()?;
    for (parent, version) in [("cache", "blake3-v1"), ("cas", "blake3")] {
        let parent = base.join(parent);
        ensure!(!parent.is_symlink(), "refusing to clean symlinked cache");
        let dir = parent.join(version);
        if dir.is_dir() {
            fs::remove_dir_all(dir)?;
        }
    }
    for suffix in ["", "-wal", "-shm"] {
        let path = base.join(format!("fingerprints-v2.sqlite{suffix}"));
        if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    println!("Cleaned Anvix local cache");
    Ok(())
}
