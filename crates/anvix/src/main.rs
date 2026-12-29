mod affected;
mod cargo;
mod cc;
mod cli;
mod cross;
#[cfg(target_os = "linux")]
mod daemon;
mod deploy;
mod editor;
mod engine;
mod frontend;
mod graph;
mod incremental;
mod input;
mod inspect;
mod js;
mod native;
mod packaging;
mod projects;
mod query;
mod rule_tests;
mod scheduler;
mod toolchain;
mod uv;
mod workspace;

use anvix_cache::{self as cache, action, fingerprint, key};
use anvix_package::{archive, archive::signing, runtime as runtime_libs};
use anvix_platform as platform;
use anvix_platform::{files, files::safe};
use anvix_runtime::sdk;
use anvix_trace::{self as trace, progress};
use anvix_typescript as typescript;
use anyhow::{Context as _, Result, bail, ensure};
use cross::Cross;
use fingerprint::hash;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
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

// JSON-facing declarations have flattened maps and omitted fields. Hash
// their named representation before embedding them in positional Postcard keys.
fn config_digest(value: impl Serialize) -> Result<String> {
    let mut hash = blake3::Hasher::new();
    serde_json::to_writer(&mut hash, &value)?;
    Ok(hash.finalize().to_string())
}

fn find(tool: &str) -> Result<PathBuf> {
    platform::find_tool(tool)
}
fn run(cmd: &mut Command) -> Result<()> {
    let _slot = scheduler::command(cmd)?;
    let mode = progress::mode();
    if mode.json {
        cmd.stdout(std::io::stderr());
    } else if mode.quiet {
        // Keep failed tool diagnostics without buffering large successful builds in memory.
        use std::io::Seek;
        let mut log = tempfile::tempfile()?;
        cmd.stdout(log.try_clone()?).stderr(log.try_clone()?);
        let result = invoke(cmd);
        if result.is_err() {
            log.rewind()?;
            std::io::copy(&mut log, &mut std::io::stderr())?;
        }
        return result;
    }
    invoke(cmd)
}
fn invoke(cmd: &mut Command) -> Result<()> {
    let _process = trace::span("process", "tool");
    let status = cmd
        .status()
        .with_context(|| format!("starting {:?}", cmd.get_program()))?;
    ensure!(
        status.success(),
        "{:?} exited with {status}",
        cmd.get_program()
    );
    Ok(())
}
fn cpp(c: &Cpp) -> Result<PathBuf> {
    safe(&c.src)?;
    let exe = find("g++")?;
    // Preprocess on each build to include transitive headers, including new shadowing files.
    let mut cmd = Command::new(&exe);
    let slot = scheduler::command(&mut cmd)?;
    let pp = cmd
        .args(&c.flags)
        .arg("-E")
        .arg(&c.src)
        .stderr(std::process::Stdio::inherit())
        .output()?;
    drop(slot);
    ensure!(pp.status.success(), "preprocess failed for {}", c.src);
    let id = key(
        "cpp-v1",
        (c, hash(&exe)?, blake3::hash(&pp.stdout).to_string()),
    )?;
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
fn asset(a: &Asset) -> Result<PathBuf> {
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
                env::current_exe()?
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
            let id = key(
                "asset-tool-v1",
                (a, hashes, hash(&exe)?, env::var("ANVIX_CACHE_SALT").ok()),
            )?;
            action(
                if tool == "tsrs" { output } else { tool },
                &id,
                output,
                |dir| {
                    let dir = platform::canonicalize(dir)?;
                    let dest = dir.join(output);
                    run(Command::new(exe)
                        .args(toolchain::prefix(tool))
                        .args(args.iter().map(|s| {
                            s.replace("{out}", &dest.to_string_lossy())
                                .replace("{dir}", &dir.to_string_lossy())
                        })))
                },
            )
        }
    }
}
fn init_graph(script: &str) -> Result<()> {
    ensure!(
        !Path::new("tsconfig.json").exists(),
        "refusing to overwrite tsconfig.json"
    );
    create_files([("BUILD.ts", script)])?;
    editor::generate(Path::new("."), true)
}
fn init() -> Result<()> {
    if projects::implicit(Path::new(".")) {
        return init_graph(&projects::script(
            Path::new("."),
            None,
            &Default::default(),
        )?);
    }
    if uv::implicit(Path::new(".")) {
        return init_graph("import { workspace } from 'anvix/uv';\nworkspace();\n");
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
            r#"import {{ binary }} from "anvix/cc";
import {{ glob }} from "anvix/core";

binary({{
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
    let meta = cargo::metadata(Path::new("Cargo.toml"), false, &Default::default())?;
    let packages = meta.workspace_packages();
    let bins = packages
        .iter()
        .flat_map(|p| &p.targets)
        .filter(|t| t.is_bin())
        .collect::<Vec<_>>();
    if packages.len() != 1
        || bins.len() != 1
        || packages[0].manifest_path.as_std_path()
            != platform::canonicalize(Path::new("Cargo.toml"))?
    {
        return init_graph("import { workspace } from 'anvix/cargo';\nworkspace();\n");
    }
    let script = format!(
        "import {{ build }} from 'anvix/legacy';\n\nbuild({{\n  bin: {},\n  cpp: [],\n  assets: {{}}\n}});\n",
        serde_json::to_string(&bins[0].name)?
    );
    let files = [
        ("build.ts", script.as_str()),
        ("anvix.d.ts", sdk::CARGO_DECLARATIONS),
        ("tsconfig.json", sdk::TEMPLATE),
    ];
    create_files(files)
}
fn create_files<const N: usize>(files: [(&str, &str); N]) -> Result<()> {
    for (path, _) in files {
        ensure!(!Path::new(path).exists(), "refusing to overwrite {path}");
    }
    for (path, body) in files {
        use std::io::Write;
        fs::File::create_new(path)?.write_all(body.as_bytes())?;
    }
    println!(
        "Created {}. Add .anvix/ to .gitignore.",
        files.map(|(path, _)| path).join(", ")
    );
    Ok(())
}
fn main() -> Result<()> {
    trace::init();
    let cli = cli::Anvix::parse();
    ensure!(
        cli.frontend.len() <= 1,
        "specify --frontend or --fe only once"
    );
    frontend::with_language(cli.frontend.first().copied(), || dispatch(cli.command))
}

fn dispatch(command: cli::Commands) -> Result<()> {
    use cli::Commands::*;
    let mut tests = rule_tests::Options::default();
    let mut report_options = cli::ReportOptions::default();
    let (op, options) = match command {
        Completion(c) => {
            return Ok(c.run_split("anvix", &mut std::io::stdout(), &mut std::io::stderr())?);
        }
        Version => {
            println!("anvix {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Cache { command } => return command.run(),
        Trace { command } => {
            return trace::display(match command {
                None => trace::View::Show(None),
                Some(cli::Trace::List) => trace::View::List,
                Some(cli::Trace::Json(r)) => trace::View::Json(r.id),
                Some(cli::Trace::Show(r)) => trace::View::Show(r.id),
                Some(cli::Trace::Diff { before, after }) => trace::View::Diff { before, after },
            });
        }
        Tsconfig(dir) => return editor::run(dir.directory),
        #[cfg(not(target_os = "linux"))]
        Daemon { command } => {
            let _ = command;
            bail!("the daemon requires Linux")
        }
        #[cfg(not(target_os = "linux"))]
        Worker { jobs } => {
            let _ = jobs;
            bail!("the daemon requires Linux")
        }
        #[cfg(target_os = "linux")]
        Daemon { command } => return daemon::control(command),
        #[cfg(target_os = "linux")]
        Worker { jobs } => {
            scheduler::select(Some(jobs))?;
            return scheduler::runtime()?.block_on(daemon::serve());
        }
        Toolchains { json } => return toolchain::list(json),
        Delta {
            base,
            target,
            algorithm,
            output,
        } => {
            return anvix_delta::create(base, target, output, packaging::codec(&algorithm)?);
        }
        Bundle { directory, binary } => return toolchain::bundle(&directory, binary),
        Tyle { command } => return frontend::tyle_build::command(command),
        Tsrs { args } => return typescript::driver(args),
        Init(dir) => {
            if let Some(dir) = dir.directory {
                env::set_current_dir(dir)?;
            }
            ensure!(
                !files::has_graph(Path::new(".")) && !Path::new("build.ts").exists(),
                "refusing to overwrite existing build script"
            );
            return init();
        }
        Clean(dir) => {
            if let Some(dir) = dir.directory {
                env::set_current_dir(dir)?;
            }
            return clean();
        }
        action @ (Repo { .. } | Fetch { .. } | Update { .. } | Override { .. } | Patch { .. }) => {
            fs::create_dir_all(".anvix")?;
            let (_lock, _index) = workspace()?;
            let config = workspace::load()?;
            return match action {
                Repo { command } => config.repo(command),
                Fetch { name } => config.fetch(name.as_deref()),
                Update { name } => config.update(name.as_deref()),
                Override {
                    name,
                    directory,
                    remove,
                } => config.set_override(name.as_deref(), directory.as_deref(), remove),
                Patch {
                    name,
                    directory,
                    output,
                    refresh,
                } => config.patch(&name, &directory, &output, refresh),
                _ => unreachable!(),
            };
        }
        Check(a) => ("check", a.into()),
        Audit {
            analysis,
            json,
            deny_unsafe,
        } => {
            let mut options: cli::Build = analysis.into();
            options.json = json;
            report_options.deny_unsafe = deny_unsafe;
            ("audit", options)
        }
        Affected(mut a) => {
            a.selection.affected = true;
            ("affected", a.into())
        }
        Query {
            analysis,
            kind: filter,
            json,
            output,
        } => {
            let mut options: cli::Build = analysis.into();
            report_options.filter = filter;
            match output.as_deref() {
                None | Some("label") => options.json = json,
                Some("json") => options.json = true,
                Some("graph") => report_options.dot = true,
                Some(_) => bail!("--output expects label, json or graph"),
            }
            ("query", options)
        }
        Explain { target, json } => {
            let label = if graph::valid(&target) {
                format!("//:{target}")
            } else {
                graph::label("", &target)?
            };
            return trace::explain(label, json);
        }
        Plan(a) => ("plan", a.into()),
        Compdb(a) => ("compdb", a.into()),
        Watch(a) => ("watch", a.into()),
        Test {
            selection,
            test_name_pattern,
            coverage,
            update_snapshots,
            watch,
        } => {
            tests = rule_tests::Options {
                pattern: test_name_pattern,
                coverage,
                update_snapshots,
                watch,
            };
            (
                "test",
                cli::Analysis {
                    selection,
                    cross: Default::default(),
                }
                .into(),
            )
        }
        Inspect {
            mut analysis,
            libs,
            size,
            diff,
            why_live,
            json,
        } => {
            ensure!(
                [libs, size, why_live.is_some()]
                    .into_iter()
                    .filter(|v| *v)
                    .count()
                    == 1,
                "specify exactly one of --libs, --size or --why-live"
            );
            ensure!(size || diff.is_none(), "--diff requires --size");
            analysis.selection.quiet |= json;
            let _input = analysis.selection.configure(false)?;
            return packaging::inspect(analysis, json, libs, diff, why_live);
        }
        Deploy {
            options,
            rollback: false,
        } => return deploy::execute(options, deploy::Action::Deploy),
        Deploy {
            options,
            rollback: true,
        }
        | Rollback(options) => return deploy::execute(options, deploy::Action::Rollback),
        Status(options) => return deploy::execute(options, deploy::Action::Status),
        Logs {
            options,
            follow,
            lines,
        } => {
            return deploy::execute(
                options,
                deploy::Action::Logs {
                    follow,
                    lines: lines.unwrap_or(100),
                },
            );
        }
        Start(options) => return deploy::execute(options, deploy::Action::Start),
        Stop(options) => return deploy::execute(options, deploy::Action::Stop),
        Restart(options) => return deploy::execute(options, deploy::Action::Restart),
        History(options) => return deploy::execute(options, deploy::Action::History),
        Package {
            analysis,
            out_dir,
            checksums,
            delta_from,
            delta_algorithm,
            update,
        } => {
            let _input = analysis.selection.configure(false)?;
            let start = Instant::now();
            let result = packaging::export(
                analysis,
                &out_dir.unwrap_or_else(|| "dist".into()),
                checksums.as_deref().unwrap_or("sha256"),
                delta_from.as_deref(),
                delta_algorithm.as_deref(),
                update,
            );
            progress::finish(start, &result);
            return result;
        }
        Build(b) => ("build", b),
        Run { local, args } => {
            return execute(
                "run",
                cli::Build {
                    json: false,
                    local,
                    cross: Default::default(),
                },
                args,
                Default::default(),
                tests,
            );
        }
    };
    execute(op, options, vec![], report_options, tests)
}

fn validate_run(graph: &graph::Graph) -> Result<()> {
    if !graph.roots.is_empty() && graph.roots.iter().all(|n| graph.nodes[n].kind.service()) {
        return Ok(());
    }
    ensure!(graph.roots.len() == 1, "run requires exactly one target");
    ensure!(
        graph.nodes[&graph.roots[0]].kind.runnable(),
        "run requires an executable target"
    );
    Ok(())
}

fn execute(
    op: &str,
    options: cli::Build,
    program: Vec<String>,
    report_options: cli::ReportOptions,
    tests: rule_tests::Options,
) -> Result<()> {
    let start = Instant::now();
    let _input = options
        .local
        .selection
        .configure(op == "build" && options.json)?;
    let result = execute_inner(op, options, program, report_options, tests);
    if op == "build" {
        progress::finish(start, &result);
    }
    result
}

fn execute_inner(
    op: &str,
    options: cli::Build,
    program: Vec<String>,
    report_options: cli::ReportOptions,
    tests: rule_tests::Options,
) -> Result<()> {
    let cli::Local {
        selection,
        cargo_native: native,
        daemon: explicit_daemon,
        no_daemon,
    } = options.local;
    scheduler::select(selection.jobs)?;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".to_owned())),
    };
    let release = selection.release || !selection.debug;
    let cross = options
        .cross
        .target
        .as_deref()
        .map(|target| Cross::new(target, options.cross.zig, options.cross.glibc.as_deref()))
        .transpose()?;
    let mut args = selection.targets.into_iter().peekable();
    if args.peek().is_some_and(|s| {
        !s.starts_with("//")
            && !s.starts_with(':')
            && s != "--"
            && Path::new(s).is_dir()
            && (!files::has_graph(Path::new("."))
                || projects::implicit(Path::new(s))
                || [
                    "WORKSPACE.ts",
                    "WORKSPACE.tyl",
                    "BUILD.ts",
                    "BUILD.tyl",
                    "build.ts",
                    "Cargo.toml",
                    "pyproject.toml",
                ]
                .iter()
                .any(|f| Path::new(s).join(f).is_file()))
    }) {
        env::set_current_dir(args.next().unwrap())?;
    }
    let implicit = cargo::implicit(Path::new(".")) || uv::implicit(Path::new("."));
    fs::create_dir_all(".anvix")?;
    // A legacy build.ts may coexist with its migrated Tyle graph.
    // Explicit TS selection still runs the legacy entry for unlabelled commands.
    let legacy_ts = frontend::preference()? == Some(frontend::Language::Ts)
        && Path::new("build.ts").is_file()
        && !files::has_ts_graph(Path::new("."));
    if implicit
        || projects::implicit(Path::new("."))
        || (!legacy_ts && files::has_graph(Path::new(".")))
        || Path::new("WORKSPACE.ts").is_file()
        || Path::new("WORKSPACE.tyl").is_file()
        || args.peek().is_some_and(|s| {
            s.starts_with("//") || s.starts_with(':') || (op == "query" && query::is_expression(s))
        })
    {
        let mut targets = vec![];
        let mut expression = None;
        for s in args {
            if op == "query" && query::is_expression(&s) {
                ensure!(
                    targets.is_empty() && expression.is_none(),
                    "pass one quoted query expression"
                );
                expression = Some(query::parse(&s, &mut targets)?);
                continue;
            }
            ensure!(expression.is_none(), "pass one quoted query expression");
            match s.as_str() {
                _ if s.starts_with("//") || s.starts_with(':') => targets.push(s),
                _ if graph::valid(&s) => targets.push(format!(":{s}")),
                _ => bail!("expected a target or -- before program arguments: {s}"),
            }
        }
        if targets.is_empty() && matches!(op, "audit" | "check" | "affected") {
            targets.push("//...".into());
        }
        let args = program.into_iter();
        #[cfg(not(target_os = "linux"))]
        {
            let _ = no_daemon;
            ensure!(!explicit_daemon, "the daemon requires Linux");
        }
        #[cfg(target_os = "linux")]
        if !no_daemon {
            let outputs = daemon::request(targets, release, native, op == "run", cross, scope)?;
            if op == "run" {
                if outputs[0].1.service {
                    return js::services(&outputs, &args.collect::<Vec<_>>());
                }
                outputs[0].1.invoke(&outputs[0].0, args)?;
            } else {
                for (name, path) in outputs {
                    progress::artifact(&name, &path.path);
                }
            }
            return Ok(());
        }
        if op == "watch" || tests.watch {
            let lock = workspace_lock()?;
            return scheduler::runtime()?.block_on(async {
                let mut engine = engine::Engine::new().await;
                watch(
                    &mut engine,
                    &targets,
                    &lock,
                    release,
                    cross.as_ref(),
                    &scope,
                    tests.watch.then_some(&tests),
                )
                .await
            });
        }
        let session =
            trace::Session::start(op, &targets, release, native, false, scheduler::jobs());
        let (lock, index) = workspace()?;
        let mut graph = graph::Graph::selected(&targets, op, cross.as_ref(), &scope, release)?;
        if native {
            graph.direct_output()?;
        }
        match op {
            "plan" => {
                println!("{}", serde_json::to_string_pretty(&graph)?);
                session.finish();
                return Ok(());
            }
            "affected" => {
                for name in &graph.roots {
                    println!("{name}");
                }
                session.finish();
                return Ok(());
            }
            "audit" => {
                let result = cli::audit(&graph, options.json, report_options.deny_unsafe);
                session.finish();
                return result;
            }
            "query" => {
                cli::query(&graph, expression.as_ref(), report_options, options.json)?;
                session.finish();
                return Ok(());
            }
            "check" => {
                session.finish();
                return Ok(());
            }
            "run" => validate_run(&graph)?,
            _ => (),
        }
        let selected = if op == "test" {
            rule_tests::select(&mut graph, &tests)?
        } else {
            Default::default()
        };
        let paths = scheduler::runtime()?.block_on(async {
            if op == "test" && graph.roots.is_empty() {
                return Ok(vec![]);
            }
            engine::Engine::new()
                .await
                .build(&graph, release, op == "compdb")
                .await
        })?;
        if op == "build" {
            for (name, path) in graph.roots.iter().zip(&paths) {
                progress::artifact(name, &path.path);
            }
        }
        drop(index);
        drop(lock);
        if op == "test" {
            rule_tests::run(&graph, &selected, &paths, release, &tests)?;
        }
        session.finish();
        if op == "run" {
            if paths[0].service {
                let outputs = graph.roots.into_iter().zip(paths).collect::<Vec<_>>();
                return js::services(&outputs, &args.collect::<Vec<_>>());
            }
            let name = &graph.roots[0];
            paths
                .into_iter()
                .next()
                .unwrap()
                .for_run(&graph.nodes[name].kind)?
                .invoke(name, args)?;
        }
        return Ok(());
    }
    ensure!(
        matches!(op, "check" | "plan" | "build" | "run"),
        "{op} requires BUILD.ts or BUILD.tyl"
    );
    ensure!(
        !scope.active() && cross.is_none() && !native && !explicit_daemon && release,
        "build options require BUILD.ts, BUILD.tyl or an automatically discovered project"
    );
    ensure!(
        args.peek().is_none() || op == "run",
        "expected an existing project directory"
    );
    let args = args.chain(program);
    let session = trace::Session::start(op, &[], false, false, false, scheduler::jobs());
    let (lock, index) = workspace()?;
    let project = frontend::plan()?;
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
    let inputs = scheduler::runtime()?.block_on(engine::cargo_inputs(&project))?;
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
    let exe = cargo::artifact(&mut cargo, &project.bin, None, Some(&project.bin))?;
    session.finish();
    drop(index);
    drop(lock);
    if op == "build" {
        progress::artifact(&project.bin, &exe);
    }
    if op == "run" {
        invoke(Command::new(exe).args(args))?
    }
    Ok(())
}

fn workspace() -> Result<(fs::File, fingerprint::Index)> {
    Ok((workspace_lock()?, fingerprint::Index::open()?))
}

fn workspace_lock() -> Result<fs::File> {
    let lock = fs::File::create(".anvix/lock")?;
    {
        let _wait = trace::span("phase", "workspace lock");
        lock.lock()?;
    }
    fingerprint::begin(&lock)?;
    Ok(lock)
}

async fn watch(
    engine: &mut engine::Engine,
    targets: &[String],
    lock: &fs::File,
    release: bool,
    cross: Option<&Cross>,
    scope: &affected::Scope,
    tests: Option<&rule_tests::Options>,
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
            // Release the SQLite snapshot before unlocking the workspace.
            let _index = fingerprint::Index::open()?;
            let session =
                trace::Session::start("watch", targets, release, false, false, scheduler::jobs());
            let mut graph = graph::Graph::selected(
                targets,
                if tests.is_some() { "test" } else { "watch" },
                cross,
                scope,
                release,
            )?;
            if let Some(options) = tests {
                let selected = rule_tests::select(&mut graph, options)?;
                let paths = if graph.roots.is_empty() {
                    vec![]
                } else {
                    engine.build(&graph, release, false).await?
                };
                drop(_index);
                lock.unlock()?;
                let result = rule_tests::run(&graph, &selected, &paths, release, options);
                lock.lock()?;
                result?;
            } else {
                let paths = engine.build(&graph, release, false).await?;
                for (name, path) in graph.roots.iter().zip(paths) {
                    println!("{name} {}", path.path.display());
                }
            }
            session.finish();
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = attempt {
            eprintln!("Error: {e:#}");
        }
        lock.unlock()?;
        progress!("WATCH", "waiting for changes");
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
    for (parent, version) in [
        ("cache", "blake3-v1"),
        ("cas", "blake3"),
        ("signed", "v1"),
        ("external", "by-name"),
        ("external", "trees"),
    ] {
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
