mod cc;
mod engine;
mod files;
mod frontend;
mod graph;
mod toolchain;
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
            let id = key(("file", file, hash(p)?))?;
            action(file, &id, "asset", |dir| {
                fs::copy(p, dir.join("asset"))?;
                Ok(())
            })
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
fn init() -> Result<()> {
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
        let mut config: serde_json::Value = serde_json::from_str(include_str!("../template.json"))?;
        config["include"] = serde_json::json!(["BUILD.ts", "rules.ts", "rules/**/*.ts"]);
        config["compilerOptions"]["noEmit"] = true.into();
        create_files([
            ("BUILD.ts", &script),
            ("rules.ts", include_str!("../rules.ts")),
            ("tsconfig.json", &serde_json::to_string_pretty(&config)?),
        ])?;
        if empty {
            fs::write(
                "main.cpp",
                "#include <iostream>\nint main() { std::cout << \"Hello from Anvix\\n\"; }\n",
            )?;
        }
        return Ok(());
    }
    let manifest = Path::new("Cargo.toml")
        .canonicalize()
        .context("init requires an existing Cargo binary package")?;
    let result = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let package = data["packages"]
        .as_array()
        .context("no packages")?
        .iter()
        .find(|p| p["manifest_path"].as_str() == manifest.to_str())
        .context("select a package directory, not the workspace root")?;
    let bins: Vec<_> = package["targets"]
        .as_array()
        .context("no targets")?
        .iter()
        .filter(|t| t["kind"][0] == "bin")
        .collect();
    ensure!(bins.len() == 1, "init requires exactly one binary");
    let script = format!(
        "build({{\n  bin: {},\n  cpp: [],\n  assets: {{}}\n}});\n",
        bins[0]["name"]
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
    if matches!(op.as_str(), "-V" | "--version" | "version") {
        println!("anvix {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if matches!(op.as_str(), "-h" | "--help" | "help") {
        println!(
            "anvix init|clean|check|plan|query|build|test|run|watch|compdb [project-directory] [--debug|--release] [target ...] [-- args...]\nanvix bundle <new-directory>"
        );
        return Ok(());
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
                || ["BUILD.ts", "build.ts"]
                    .iter()
                    .any(|f| Path::new(s).join(f).is_file()))
    }) {
        env::set_current_dir(args.next().unwrap())?;
    }
    if op == "clean" {
        ensure!(args.peek().is_none(), "usage: anvix clean [directory]");
        return clean();
    }
    let ts = toolchain::compiler()?;
    fs::create_dir_all(".anvix")?;
    let lock = fs::File::create(".anvix/lock")?;
    lock.lock()?;
    fingerprint::begin(&lock)?;
    let index = fingerprint::Index::open()?;
    if Path::new("BUILD.ts").is_file()
        || args
            .peek()
            .is_some_and(|s| s.starts_with("//") || s.starts_with(':'))
    {
        let mut targets = vec![];
        let mut release = true;
        while let Some(s) = args.next_if(|s| s != "--") {
            match s.as_str() {
                "--debug" => release = false,
                "--release" => release = true,
                _ if s.starts_with("//") || s.starts_with(':') => targets.push(s),
                _ if graph::valid(&s) => targets.push(format!(":{s}")),
                _ => bail!("expected a target or -- before program arguments: {s}"),
            }
        }
        if targets.is_empty() {
            targets.push(if op == "check" { "//..." } else { "//:all" }.into());
        }
        args.next_if(|s| s == "--");
        ensure!(
            op == "run" || args.peek().is_none(),
            "expected target labels"
        );
        if op == "watch" {
            let engine = engine::Engine::new().await;
            return watch(&engine, &ts, &targets, &lock, release).await;
        }
        let graph = graph::Graph::load(&ts, &targets, &op)?;
        match op.as_str() {
            "plan" => {
                println!("{}", serde_json::to_string_pretty(&graph)?);
                return Ok(());
            }
            "query" => {
                for name in graph.nodes.keys() {
                    println!("{name}");
                }
                return Ok(());
            }
            "check" => return Ok(()),
            "run" => {
                ensure!(graph.roots.len() == 1, "run requires exactly one target");
                ensure!(
                    !matches!(
                        graph.nodes[&graph.roots[0]].kind,
                        graph::Kind::CommandTest { .. }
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
                ensure!(
                    !matches!(graph.nodes[name].kind, graph::Kind::CommandTest { .. }),
                    "use test for {name}"
                );
                println!("{name} {}", path.path.display());
            }
        }
        drop(index);
        drop(lock);
        if op == "test" {
            for (name, path) in graph.roots.iter().zip(paths) {
                path.test(name)?;
                println!("PASS {name}");
            }
        } else if op == "run" {
            run(Command::new(&paths[0].path).args(args))?;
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
    let project = frontend::plan(&ts)?;
    if op == "check" {
        return Ok(());
    }
    if op == "plan" {
        println!("{}", serde_json::to_string_pretty(&project)?);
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
    let exe = cargo_artifact(&mut cargo, &project.bin)?;
    drop(index);
    drop(lock);
    if op == "run" {
        run(Command::new(exe).args(args))?
    }
    Ok(())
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
            let graph = graph::Graph::load(ts, targets, "watch")?;
            let paths = engine.build(&graph, release, ts, false).await?;
            for (name, path) in graph.roots.iter().zip(paths) {
                println!("{name} {}", path.path.display());
            }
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

fn cargo_artifact(cargo: &mut Command, bin: &str) -> Result<PathBuf> {
    eprintln!(" CARGO  {}", bin);
    let out = cargo.stderr(std::process::Stdio::inherit()).output()?;
    ensure!(out.status.success(), "Cargo build failed");
    let mut exe = None;
    for line in out.stdout.split(|&b| b == 10).filter(|l| !l.is_empty()) {
        let x: serde_json::Value = serde_json::from_slice(line)?;
        if x["target"]["name"] == bin
            && let Some(p) = x["executable"].as_str()
        {
            eprintln!(" {}  {p}", if x["fresh"] == true { "HIT" } else { "BUILT" });
            exe = Some(p.to_owned());
        }
    }
    Ok(exe.context("Cargo did not report the binary")?.into())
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
