use super::*;
use allocative::Allocative;
use async_trait::async_trait;
use derive_more::Display;
use dice::{
    BranchId, CancellationContext, DetectCycles, Dice, DiceComputations, DiceKeyDyn,
    EqualityBehavior, InjectedKey, Key, NoValueSerialize, ValueSerialize,
};
use graph::{Graph, Kind, Rule, package};
use lasso::{Key as _, Spur, ThreadedRodeo};
use pagable::{Pagable, pagable_typetag};
use platform::{command_path, replace_command_path};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock};

const WRITE_FILE: &str = "anvix:write-file";

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize, Deserialize)]
pub struct Product {
    pub path: PathBuf,
    in_package: bool,
    pub service: bool,
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

impl Product {
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            in_package: false,
            service: false,
            args: vec![],
            env: BTreeMap::new(),
        }
    }
    // Resolve launchers while the graph is available. Only the client
    // executes the program, with its own stdin and terminal.
    pub fn for_run(mut self, kind: &Kind) -> Result<Self> {
        if let Kind::ToolBuild {
            launcher,
            out: Some(out),
            ..
        } = kind
            && let Some((tool, params)) = launcher.split_first()
        {
            self.args = launcher_args(&self.path, out, params)?;
            self.path = tool.into();
            self.in_package = true;
        }
        Ok(self)
    }
    pub fn command(&self, name: &str) -> Command {
        let mut cmd = Command::new(&self.path);
        if self.in_package {
            cmd.current_dir(Path::new(".").join(package(name)));
        }
        cmd.envs(&self.env).args(&self.args);
        cmd
    }
    pub fn test(&self, name: &str) -> Result<()> {
        run(&mut self.command(name))
    }
    pub fn invoke(&self, name: &str, args: impl IntoIterator<Item = String>) -> Result<()> {
        invoke(self.command(name).args(args))
    }
}

fn launcher_args(path: &Path, out: &str, params: &[String]) -> Result<Vec<String>> {
    // {dir} is the snapshot root, including for nested Java package paths.
    let dir = path
        .ancestors()
        .nth(Path::new(out).components().count())
        .context("missing artifact root")?;
    Ok(params
        .iter()
        .map(|s| {
            let mut value = s.clone();
            replace_command_path(&mut value, "{dir}", dir);
            replace_command_path(&mut value, "{out}", path);
            value
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize)]
struct Launcher {
    index: usize,
    out: Arc<str>,
    params: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize)]
struct Input {
    rule: Arc<Rule>,
    exe: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    launcher: Option<Box<Launcher>>,
    fingerprint: String,
    // Already part of the fingerprint. Keep it to recheck source inputs
    // before publishing a newly generated cache entry.
    #[serde(skip)]
    tool_hash: String,
    #[serde(skip)]
    managed: BTreeMap<String, String>,
    #[serde(skip)]
    remote: Option<cache::Settings>,
    release: bool,
    includes: Vec<PathBuf>,
}

pub fn tool_index(tool: &str) -> Option<usize> {
    tool.strip_prefix("{dep:")?.strip_suffix('}')?.parse().ok()
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct SourceDigest {
    content: [u8; 32],
    mode: u32,
}

impl SourceDigest {
    pub(crate) fn file(path: &Path) -> Result<Self> {
        let meta = path
            .metadata()
            .with_context(|| path.display().to_string())?;
        Self::read(path, &meta)
    }

    fn read(path: &Path, meta: &fs::Metadata) -> Result<Self> {
        Ok(Self {
            content: *fingerprint::digest(path, meta)?.as_bytes(),
            mode: platform::mode(meta),
        })
    }
}

fn source_key(
    pkg: &Path,
    sources: &[String],
    headers: &[String],
    tool: &str,
    salt: Option<String>,
) -> Result<String> {
    let files = sources
        .iter()
        .chain(headers)
        .filter(|s| !s.starts_with("//"))
        .map(|s| SourceDigest::file(&pkg.join(s)))
        .collect::<Result<Vec<_>>>()?;
    key("inputs-v2", (files, tool, salt))
}

// A scan can be larger than the shared fingerprint LRU. Revalidate stamps
// in parallel (including mmap writes and symlink targets), and update only
// changed digests. Keep the same ordered action key as the scalar path.
struct Batch {
    entries: Vec<([u8; 56], SourceDigest)>,
    digest: String,
}
fn batch_fingerprint(
    pkg: &Path,
    srcs: &[String],
    headers: &[String],
    tool: &str,
    salt: Option<String>,
) -> Result<String> {
    static BATCHES: LazyLock<quick_cache::sync::Cache<String, Arc<Batch>>> =
        LazyLock::new(|| quick_cache::sync::Cache::new(16));
    let id = key("batch", (pkg, srcs, headers, tool, &salt))?;
    let previous = BATCHES.get(&id);
    let event = trace::span("inputs", "batch");
    let mut entries;
    let mut stable = true;
    if let Some(batch) = previous {
        let changes = srcs
            .par_iter()
            .chain(headers.par_iter())
            .zip(&batch.entries)
            .enumerate()
            .filter_map(|(i, (file, (stamp, _)))| {
                let path = pkg.join(file);
                let meta = path.metadata().with_context(|| path.display().to_string());
                match meta {
                    Ok(m) if fingerprint::stamp(&m) == *stamp => None,
                    other => Some(other.map(|m| (i, path, m))),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        if changes.is_empty() {
            event.record("outcome", "hit");
            return Ok(batch.digest.clone());
        }
        event.record("outcome", "update");
        entries = batch.entries.clone();
        for (i, path, meta) in changes {
            stable &= !fingerprint::recent(&meta);
            entries[i] = (fingerprint::stamp(&meta), SourceDigest::read(&path, &meta)?);
        }
    } else {
        event.record("outcome", "miss");
        entries = Vec::with_capacity(srcs.len() + headers.len());
        for file in srcs.iter().chain(headers) {
            let path = pkg.join(file);
            let meta = path
                .metadata()
                .with_context(|| path.display().to_string())?;
            stable &= !fingerprint::recent(&meta);
            entries.push((fingerprint::stamp(&meta), SourceDigest::read(&path, &meta)?));
        }
    }
    let files: Vec<_> = entries.iter().map(|(_, digest)| *digest).collect();
    let digest = key("inputs-v2", (files, tool, salt))?;
    if stable {
        BATCHES.insert(
            id,
            Arc::new(Batch {
                entries,
                digest: digest.clone(),
            }),
        );
    }
    Ok(digest)
}

#[derive(Clone)]
struct ResolvedTool {
    path: PathBuf,
    digest: String,
    env: BTreeMap<String, String>,
}

type Tools = quick_cache::sync::Cache<String, ResolvedTool>;

fn resolve_tool(pkg: &Path, tool: &str, graph: &Graph) -> Result<ResolvedTool> {
    let mut managed = BTreeMap::new();
    let path = if platform::is_tool_path(tool) {
        platform::find_tool(std::path::absolute(pkg.join(tool))?)?
    } else if let Some(exe) = graph.workspace.resolve(tool)? {
        managed.insert(
            "PATH".into(),
            workspace::tool_path(&exe)?
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 tool PATH"))?,
        );
        exe
    } else {
        find(tool)?
    };
    if matches!(tool, "cargo" | "rustc" | "cargo-zigbuild")
        && let Some(version) = graph.workspace.rust_version()
    {
        managed.insert("RUSTUP_TOOLCHAIN".into(), version.to_owned());
        if tool == "cargo-zigbuild"
            && let Some(cargo) = graph.workspace.resolve("cargo")?
        {
            managed.insert(
                "PATH".into(),
                workspace::tool_path(&cargo)?
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("non-UTF-8 tool PATH"))?,
            );
        }
    }
    if matches!(tool, "python" | "python3") && !managed.is_empty() {
        managed.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
    }
    let mut digest = graph.workspace.identity(tool, hash(&path)?)?;
    let mut pinned_go = tool == "go" && !managed.is_empty();
    // Lisette invokes Go by name, including during check and test.
    if tool == "lis"
        && let Some(go) = graph.workspace.resolve("go")?
    {
        managed.insert(
            "PATH".into(),
            workspace::tool_path(&go)?
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF-8 tool PATH"))?,
        );
        digest = key(
            "go-tool",
            (digest, graph.workspace.identity("go", hash(&go)?)?),
        )?;
        pinned_go = true;
    }
    if pinned_go {
        // Let the selected Go binary locate its own compiler and standard library.
        managed.insert("GOTOOLCHAIN".into(), "local".into());
        managed.insert("GOROOT".into(), String::new());
    }
    Ok(ResolvedTool {
        path,
        digest,
        env: managed,
    })
}

impl Input {
    fn read(name: &str, graph: &Graph, release: bool, tools: &Tools) -> Result<Self> {
        let pkg = Path::new(package(name));
        let mut rule = graph.action_rule(name);
        let mut includes = vec![];
        if rule.kind.cc().is_some()
            || (matches!(rule.kind, Kind::CargoBinary(_) | Kind::CargoLibrary(_))
                && rule
                    .deps
                    .iter()
                    .any(|dep| matches!(graph.nodes[dep].kind, Kind::CcLibrary(_))))
        {
            includes = cc::resolve(Arc::make_mut(&mut rule), graph)?;
        } else if rule.native.is_some() {
            native::resolve(Arc::make_mut(&mut rule), graph)?;
        }
        let tool = match &rule.kind {
            Kind::Filegroup => "",
            Kind::JsTask(script) => script.manager.as_str(),
            Kind::Genrule { tool, .. }
            | Kind::CommandTest { tool, .. }
            | Kind::CommandRun { tool, .. }
            | Kind::ToolBuild { tool, .. } => tool.as_ref(),
            Kind::UvRun(_) | Kind::UvTest(_) | Kind::UvWheel(_) | Kind::UvSync(_) => "uv",
            Kind::CargoBinary(_) | Kind::CargoLibrary(_)
                if rule.cross.as_ref().is_some_and(|c| c.zig) =>
            {
                "cargo-zigbuild"
            }
            Kind::CargoBinary(_) | Kind::CargoLibrary(_) | Kind::CargoTest(_) => "cargo",
            _ if rule.cross.as_ref().is_some_and(|c| c.zig) => "zig",
            _ if rule.cross.is_some() => "clang++",
            _ if rule.kind.cc().is_some_and(|c| c.clang) => "clang++",
            _ => "g++",
        };
        let resolve = |tool: &str| {
            if platform::is_tool_path(tool) {
                resolve_tool(pkg, tool, graph)
            } else {
                tools.get_or_insert_with(tool, || resolve_tool(pkg, tool, graph))
            }
        };
        let mut launcher = None;
        let mut managed = BTreeMap::new();
        let (exe, tool_hash) = if matches!(rule.kind, Kind::Filegroup) {
            (PathBuf::new(), String::new())
        } else if let Some(idx) = tool_index(tool) {
            let dep = rule
                .deps
                .get(idx)
                .with_context(|| format!("invalid tool reference for {name}"))?;
            if let Kind::ToolBuild {
                out: Some(out),
                launcher: command,
                ..
            } = &graph.nodes[graph.actual(dep)].kind
                && let Some((program, params)) = command.split_first()
            {
                let resolved = resolve(program)?;
                managed = resolved.env;
                launcher = Some(Box::new(Launcher {
                    index: idx,
                    out: out.clone(),
                    params: params.to_vec(),
                }));
                (resolved.path, resolved.digest)
            } else {
                (PathBuf::new(), String::new())
            }
        } else if let Kind::Genrule { tool, args, .. } = &rule.kind
            && matches!(tool.as_ref(), archive::TOOL | archive::BUNDLE)
        {
            packaging::backend(archive::required_tool(&args.strings())?)?
        } else if let Kind::Genrule { tool, args, .. } = &rule.kind
            && tool.as_ref() == runtime_libs::TOOL
        {
            packaging::backend(runtime_libs::required_tool(&args.strings())?)?
        } else if let Kind::Genrule { args, .. } = &rule.kind
            && rule.kind.is_signing()
        {
            packaging::backend(Some(signing::tool(&args.strings())?))?
        } else if let Kind::Genrule { args, .. } = &rule.kind
            && workspace::prebuilt::handles(tool)
        {
            (
                PathBuf::new(),
                workspace::prebuilt::fingerprint(tool, &args.strings(), pkg)?,
            )
        } else if matches!(tool, WRITE_FILE | deploy::TOOL) {
            (PathBuf::new(), "write-file-v1".into())
        } else if tool == "tsrs" {
            (env::current_exe()?, toolchain::compiler_fingerprint()?)
        } else {
            let resolved = resolve(tool)?;
            managed = resolved.env;
            (resolved.path, resolved.digest)
        };
        let tool_hash = if let Kind::JsTask(s) = &rule.kind {
            s.fingerprint(&tool_hash)?
        } else {
            tool_hash
        };
        let headers = rule.kind.cc().map_or(&[][..], |c| c.hdrs.as_slice());
        let salt = env::var("ANVIX_CACHE_SALT").ok();
        let fingerprint = if rule.srcs.len() >= 512
            && incremental::epoch().is_some()
            && !rule.srcs.iter().any(|s| s.starts_with("//"))
        {
            batch_fingerprint(pkg, &rule.srcs, headers, &tool_hash, salt)?
        } else {
            source_key(pkg, &rule.srcs, headers, &tool_hash, salt)?
        };
        let remote = match rule.kind {
            Kind::JsTask(_) | Kind::Genrule { .. } => graph.workspace.remote.clone(),
            _ => None,
        };
        Ok(Self {
            remote,
            launcher,
            rule,
            exe,
            fingerprint,
            tool_hash,
            managed,
            release,
            includes,
        })
    }

    fn execute(&self, name: &str, deps: &[PathBuf]) -> Result<Product> {
        let target = trace::span("target", name);
        target.record("key", self.fingerprint.as_str());
        let pkg = Path::new(".").join(package(name));
        // Borrow the ordinary list, copying it only for generated inputs.
        let mut sources = std::borrow::Cow::Borrowed(self.rule.srcs.as_slice());
        for (slot, src) in self.rule.srcs.iter().enumerate() {
            if src.starts_with("//") {
                let index = self
                    .rule
                    .deps
                    .iter()
                    .position(|dep| dep == src)
                    .context("missing generated input")?;
                sources.to_mut()[slot] = deps[index].to_string_lossy().into_owned();
            }
        }
        let native = if self.rule.kind.cc().is_none() {
            native::Bound::bind(&self.rule, &self.rule.deps, deps)?
        } else {
            native::Bound::default()
        };
        let expand = |args: &mut dyn Iterator<Item = &str>,
                      dir: Option<(&Path, &Path)>|
         -> Result<Vec<String>> {
            let mut expanded = Vec::new();
            for arg in args {
                // Embedded scripts are source code. Only expand placeholders in their argv.
                if let Some(literal) = arg.strip_prefix("{literal}") {
                    expanded.push(literal.to_owned());
                    continue;
                }
                if arg == "{srcs}" {
                    expanded.extend(
                        sources
                            .iter()
                            .map(|src| command_path(Path::new(src)).into_owned()),
                    );
                    continue;
                }
                if self.rule.native.is_some() && native.expand(arg, &mut expanded) {
                    continue;
                }
                let mut value = arg
                    .replace(
                        "{configuration}",
                        if self.release { "Release" } else { "Debug" },
                    )
                    .replace("{profile}", if self.release { "release" } else { "dev" });
                if self.rule.native.is_some() && value.contains("{sysroot}") {
                    let root = native
                        .root
                        .as_ref()
                        .context("{sysroot} requires native.sysroot")?;
                    replace_command_path(&mut value, "{sysroot}", root);
                }
                if let Some(cross) = &self.rule.cross {
                    value = value.replace("{target}", &cross.target);
                }
                if let Some((dir, dest)) = dir {
                    if value.contains("{out:posix}") {
                        // Nested word lists (lis --go-flags) need one quoted output argument.
                        let quoted = dest.to_string_lossy().replace('\'', "'\\''");
                        value = value.replace("{out:posix}", &format!("'{quoted}'"));
                    }
                    replace_command_path(&mut value, "{out}", dest);
                    replace_command_path(&mut value, "{dir}", dir);
                }
                for (i, path) in deps.iter().enumerate() {
                    replace_command_path(&mut value, &format!("{{dep:{i}}}"), path);
                    if let Some(parent) = path.parent() {
                        replace_command_path(&mut value, &format!("{{depdir:{i}}}"), parent);
                    }
                }
                if value.contains("{src:") {
                    for (i, path) in sources.iter().enumerate() {
                        replace_command_path(&mut value, &format!("{{src:{i}}}"), Path::new(path));
                    }
                }
                ensure!(
                    !value.contains("{src:")
                        && !value.contains("{dep:")
                        && !value.contains("{depdir:"),
                    "invalid input in {arg}"
                );
                expanded.push(value);
            }
            Ok(expanded)
        };
        let environment = |values: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>> {
            let mut env = self.managed.clone();
            for (k, v) in values {
                ensure!(
                    !matches!(
                        v.as_str(),
                        "{srcs}" | "{native:libs}" | "{native:cflags}" | "{native:ldflags}"
                    ),
                    "{v} can only expand in an argument list"
                );
                env.insert(
                    k.clone(),
                    expand(&mut std::iter::once(v.as_str()), None)?.remove(0),
                );
            }
            native.environment(&mut env, self.rule.kind.cargo().is_some())?;
            Ok(env)
        };
        let tool_path = |tool: &str| match (&self.launcher, tool_index(tool)) {
            (None, Some(idx)) => &deps[idx],
            _ => &self.exe,
        };
        let prefix = |tool: &str| -> Result<Vec<String>> {
            if let Some(launcher) = &self.launcher {
                launcher_args(&deps[launcher.index], &launcher.out, &launcher.params)
            } else {
                Ok(toolchain::prefix(tool)
                    .iter()
                    .map(|s| s.to_string())
                    .collect())
            }
        };
        let path = match &self.rule.kind {
            Kind::Filegroup => {
                let id = key("filegroup-v1", (name, &self.fingerprint, &sources))?;
                action(name, &id, "files.json", |dir| {
                    fs::write(dir.join("files.json"), serde_json::to_vec(&sources)?)?;
                    Ok(())
                })?
            }
            Kind::JsTask(script) => {
                if script.task.persistent {
                    let mut args = script.args(&self.rule.name);
                    if script.manager == js::Manager::Npm {
                        args.push("--".into());
                    }
                    return Ok(Product {
                        path: self.exe.clone(),
                        in_package: true,
                        service: true,
                        args,
                        env: self.managed.clone(),
                    });
                }
                script.build(
                    name,
                    &self.exe,
                    &key(
                        "js-rule",
                        (config_digest(&self.rule)?, &self.fingerprint, self.release),
                    )?,
                    deps,
                    self.remote.as_ref(),
                )?
            }
            Kind::ToolBuild {
                tool,
                args,
                env,
                out,
                ..
            } => {
                let mut cmd = Command::new(tool_path(tool));
                cmd.args(prefix(tool)?)
                    .current_dir(&pkg)
                    .envs(environment(env)?);
                if let Some(out) = out {
                    let temp = tempfile::tempdir_in(".anvix")?;
                    let dir = platform::canonicalize(temp.path())?;
                    let dest = dir.join(out.as_ref());
                    fs::create_dir_all(dest.parent().unwrap())?;
                    run(cmd.args(expand(
                        &mut args.iter().map(String::as_str),
                        Some((&dir, &dest)),
                    )?))?;
                    cache::snapshot(name, out, &dir)?
                } else {
                    progress::action(progress::Action::Run, name);
                    run(cmd.args(expand(&mut args.iter().map(String::as_str), None)?))?;
                    platform::canonicalize(pkg)?
                }
            }
            Kind::CommandRun { tool, args, env }
            | Kind::CommandTest {
                tool, args, env, ..
            } => {
                return Ok(Product {
                    in_package: true,
                    service: false,
                    path: tool_path(tool).clone(),
                    args: prefix(tool)?
                        .into_iter()
                        .chain(expand(&mut args.iter().map(String::as_str), None)?)
                        .collect(),
                    env: environment(env)?,
                });
            }
            Kind::Genrule {
                tool,
                args,
                out,
                env,
                publish,
                package,
            } => {
                if self.rule.kind.is_signing() {
                    progress::action(progress::Action::Run, name);
                    return signing::build(run, &args.strings(), &sources, &pkg, &self.exe, out)
                        .map(Product::file);
                }
                let mut input = self.clone();
                // Export settings do not change the tool invocation or its cached output.
                if (*package || !publish.is_empty())
                    && let Kind::Genrule {
                        publish, package, ..
                    } = &mut Arc::make_mut(&mut input.rule).kind
                {
                    *package = false;
                    publish.clear();
                }
                // A profile-independent SDK can be shared by debug and release.
                if !args
                    .iter()
                    .chain(env.values().map(String::as_str))
                    .any(|s| s.contains("{profile}") || s.contains("{configuration}"))
                {
                    input.release = false;
                }
                // Opted-in portable recipes identify immutable dependencies by
                // their action key and output path, not the checkout location.
                let shared = env::var("ANVIX_CACHE_GENRULES").as_deref() == Ok("1")
                    && (self.remote.is_some() || env::var_os("ANVIX_CACHE_URL").is_some());
                let portable;
                let (version, inputs) = if shared || cache::global_enabled() {
                    let root = env::current_dir()?;
                    if let Ok(relative) = input.exe.strip_prefix(&root) {
                        input.exe = relative.to_owned();
                    }
                    portable = deps
                        .iter()
                        .map(|p| cache::dependency(&root, p))
                        .collect::<Result<Vec<_>>>()?;
                    // Windows command placeholders now emit native paths.
                    (
                        if cfg!(windows) {
                            "portable-genrule-v3"
                        } else {
                            "portable-genrule-v2"
                        },
                        portable.as_slice(),
                    )
                } else {
                    (
                        if cfg!(windows) {
                            "target-v4"
                        } else {
                            "target-v3"
                        },
                        deps,
                    )
                };
                let id = key(
                    version,
                    (
                        name,
                        config_digest(input)?,
                        inputs,
                        env::consts::OS,
                        env::consts::ARCH,
                    ),
                )?;
                cache::generated(name, &id, out, publish, self.remote.as_ref(), |dir| {
                    let dir = platform::canonicalize(dir)?;
                    let dest = dir.join(out.as_ref());
                    if matches!(tool.as_ref(), WRITE_FILE | deploy::TOOL) {
                        // Literal SDK output must never undergo command placeholder expansion.
                        let body = args.strings();
                        let [text, ..] = body.as_ref() else {
                            bail!("expected one file body")
                        };
                        fs::create_dir_all(dest.parent().unwrap())?;
                        fs::write(&dest, text)?;
                        if tool.as_ref() == deploy::TOOL {
                            deploy::stage(&body[1], &sources, &pkg, &dir)?;
                        }
                    } else if workspace::prebuilt::handles(tool) {
                        workspace::prebuilt::build(tool, &args.strings(), deps, &pkg, &dest)?;
                    } else if tool.as_ref() == runtime_libs::TOOL {
                        runtime_libs::build(run, &args.strings(), deps, &self.exe, &dest)?;
                    } else if matches!(tool.as_ref(), archive::TOOL | archive::BUNDLE) {
                        archive::build(run, &args.strings(), &sources, &pkg, &self.exe, &dest)?;
                    } else {
                        if args.iter().any(|s| s.contains("{out}")) {
                            fs::create_dir_all(dest.parent().unwrap())?;
                        }
                        run(Command::new(tool_path(tool))
                            .current_dir(&pkg)
                            .args(prefix(tool)?)
                            .envs(environment(env)?)
                            .args(expand(&mut args.iter(), Some((&dir, &dest)))?))?;
                    }
                    // An editor or the generator itself may have updated a
                    // declared input since analysis. Never publish under a stale key.
                    if !self.rule.srcs.is_empty() {
                        let current = source_key(
                            &pkg,
                            &self.rule.srcs,
                            &[],
                            &self.tool_hash,
                            env::var("ANVIX_CACHE_SALT").ok(),
                        )?;
                        ensure!(
                            current == self.fingerprint,
                            "{name}: inputs changed during execution, retry the build"
                        );
                    }
                    Ok(())
                })?
            }
            Kind::UvRun(opts) | Kind::UvTest(opts) | Kind::UvSync(opts) | Kind::UvWheel(opts) => {
                let mut env = self.managed.clone();
                env.extend(
                    deps.iter()
                        .enumerate()
                        .map(|(i, p)| (format!("ANVIX_DEP_{i}"), p.display().to_string())),
                );
                let mut cmd = Command::new(&self.exe);
                cmd.envs(&env);
                match self.rule.kind {
                    Kind::UvWheel(_) => uv::wheel(name, cmd, opts)?,
                    Kind::UvSync(_) => uv::sync(cmd, opts)?,
                    _ => {
                        return Ok(Product {
                            in_package: true,
                            service: false,
                            path: self.exe.clone(),
                            args: opts.command("run"),
                            env,
                        });
                    }
                }
            }
            Kind::CargoTest(opts) => {
                return Ok(Product {
                    in_package: true,
                    service: false,
                    path: self.exe.clone(),
                    args: opts.args("test", self.release),
                    env: environment(&opts.env)?
                        .into_iter()
                        .chain(
                            deps.iter()
                                .enumerate()
                                .map(|(i, p)| (format!("ANVIX_DEP_{i}"), p.display().to_string())),
                        )
                        .collect(),
                });
            }
            Kind::CargoBinary(opts) | Kind::CargoLibrary(opts) => {
                let mut cmd = Command::new(&self.exe);
                cmd.current_dir(&pkg).envs(environment(&opts.env)?);
                for (i, dep) in deps.iter().enumerate() {
                    cmd.env(format!("ANVIX_DEP_{i}"), dep);
                }
                let links = native.link_inputs(deps);
                cargo::build(
                    name,
                    opts,
                    self.release,
                    cmd,
                    links,
                    &self.fingerprint,
                    self.rule.cross.as_ref().is_some_and(|c| c.zig),
                )?
            }
            _ => cc::build(name, &self.rule, &self.includes, deps, self.release)?,
        };
        Ok(Product::file(path))
    }
}

// DICE keys live only as long as their engine. Never serialize these local
// IDs into an action digest or use them as labels in diagnostics.
#[derive(Default)]
struct Labels(ThreadedRodeo);

impl Labels {
    fn id(&self, name: &str) -> u32 {
        self.0.get_or_intern(name).into_usize() as u32
    }

    fn name(&self, id: u32) -> &str {
        self.0
            .resolve(&Spur::try_from_usize(id as usize).expect("valid label ID"))
    }
}

#[derive(Clone, Copy, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[pagable_typetag(DiceKeyDyn)]
struct Definition(u32);

impl InjectedKey for Definition {
    type Value = Arc<Input>;
    fn equality_behavior() -> EqualityBehavior<Self::Value> {
        EqualityBehavior::Compare(PartialEq::eq)
    }
    fn value_serialize() -> impl ValueSerialize<Value = Self::Value> {
        NoValueSerialize::new()
    }
}

#[derive(Clone, Copy, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[pagable_typetag(DiceKeyDyn)]
struct Build(u32);

pub async fn build_many(ctx: &mut DiceComputations<'_>, names: &[String]) -> Result<Vec<Product>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let labels = ctx.global_data().get::<Arc<Labels>>()?;
    let keys = names
        .iter()
        .map(|name| Build(labels.id(name)))
        .collect::<Vec<_>>();
    build_keys(ctx, &keys).await
}

async fn build_keys(ctx: &mut DiceComputations<'_>, keys: &[Build]) -> Result<Vec<Product>> {
    ctx.compute_join(keys, async |ctx, key| {
        ctx.compute(key).await?.clone().map_err(anyhow::Error::msg)
    })
    .await
    .into_iter()
    .collect()
}

impl Build {
    async fn build(&self, ctx: &mut DiceComputations<'_>, labels: Arc<Labels>) -> Result<Product> {
        let input = ctx.compute(&Definition(self.0)).await?.clone();
        // Wait for successful, output-free steps without inventing an
        // artifact, changing positional arguments, or hashing a directory.
        if !input.rule.after.is_empty() {
            build_many(ctx, &input.rule.after).await?;
        }
        let deps = build_many(ctx, &input.rule.deps)
            .await?
            .into_iter()
            .map(|p| p.path)
            .collect::<Vec<_>>();
        let id = self.0;
        scheduler::dispatch(move || input.execute(labels.name(id), &deps)).await
    }
}

#[async_trait]
impl Key for Build {
    type Value = Result<Product, String>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let labels = ctx
            .global_data()
            .get::<Arc<Labels>>()
            .expect("engine labels")
            .clone();
        self.build(ctx, labels.clone())
            .await
            .map_err(|e| format!("{}: {e:#}", labels.name(self.0)))
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
    fn equality_behavior() -> EqualityBehavior<Self::Value> {
        EqualityBehavior::Compare(PartialEq::eq)
    }
    fn value_serialize() -> impl ValueSerialize<Value = Self::Value> {
        NoValueSerialize::new()
    }
}

// Only a successful build can supply roots for the next request. Keep the
// exact injected values so equality includes non-serialized provider settings.
struct Previous {
    inputs: Vec<(Definition, Arc<Input>)>,
    roots: Vec<Build>,
    products: Vec<Product>,
}

pub struct Engine {
    labels: Arc<Labels>,
    largest_graph: usize,
    previous: Option<Previous>,
    dice: Arc<Dice>,
    branch: BranchId,
}

impl Engine {
    pub async fn new() -> Self {
        let labels = Arc::new(Labels::default());
        let mut builder = Dice::builder();
        builder.set(labels.clone());
        let dice = builder.build(DetectCycles::Enabled);
        let branch = dice.new_root().await;
        Self {
            labels,
            largest_graph: 0,
            dice,
            branch,
            previous: None,
        }
    }
    pub async fn build(
        &mut self,
        graph: &Graph,
        release: bool,
        compdb: bool,
    ) -> Result<Vec<Product>> {
        graph.workspace.prepare(graph)?;
        let prepare = trace::span("phase", "inputs and invalidation");
        // Keep BTreeMap order for deterministic errors and DICE updates.
        // A source-only group is flattened into the consumer. Produce its
        // manifest only when requested explicitly or referenced as an artifact.
        let mut manifests = std::collections::BTreeSet::new();
        if graph
            .nodes
            .values()
            .any(|r| matches!(r.kind, Kind::Filegroup))
        {
            for name in graph.roots.iter().chain(
                graph
                    .nodes
                    .values()
                    .filter(|r| !matches!(r.kind, Kind::Alias | Kind::Filegroup))
                    .flat_map(|r| r.artifact_deps()),
            ) {
                let actual = graph.actual(name);
                if matches!(graph.nodes[actual].kind, Kind::Filegroup) {
                    manifests.insert(actual);
                }
            }
        }
        let nodes: Vec<_> = graph
            .nodes
            .iter()
            .filter(|(name, rule)| match rule.kind {
                Kind::Alias | Kind::RuleTest { .. } | Kind::ConfigSetting { .. } => false,
                Kind::Filegroup => manifests.contains(name.as_str()),
                _ => true,
            })
            .collect();
        // Label IDs cannot be evicted independently of DICE keys. Rotate
        // both after sustained target churn, keeping at least two full
        // graphs and allowing small workspaces to switch targets freely.
        if self.labels.0.len() > self.largest_graph.saturating_mul(2).max(4096) {
            *self = Self::new().await;
        }
        self.largest_graph = self.largest_graph.max(nodes.len());
        // PATH and managed toolchains can change between requests. Only
        // share resolution of package-independent tools within this build.
        let tools = Tools::new(64);
        let labels = &self.labels;
        let roots: Vec<_> = graph
            .roots
            .iter()
            .map(|name| Build(labels.id(graph.actual(name))))
            .collect();
        let previous = self.previous.take().filter(|prev| {
            !compdb
                && prev.roots == roots
                && prev.inputs.len() == nodes.len()
                && prev
                    .inputs
                    .iter()
                    .zip(&nodes)
                    .all(|((key, _), (name, _))| labels.name(key.0) == *name)
        });
        let mut update = self.dice.updater(self.branch);
        let mut dirty = Vec::new();
        let (inputs, prior_products) = if let Some(mut prev) = previous {
            // Reuse the Arc held by DICE for equal inputs. A failed update
            // drops this snapshot, forcing a complete injection next time.
            let changed = prev
                .inputs
                .par_iter_mut()
                .zip(&nodes)
                .with_min_len(32)
                .map(|((def, value), (name, _))| -> Result<_> {
                    let input = Input::read(name, graph, release, &tools)?;
                    if **value == input {
                        return Ok(None);
                    }
                    *value = Arc::new(input);
                    Ok(Some((*def, value.clone())))
                })
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(Result::transpose)
                .collect::<Result<Vec<_>>>()?;
            dirty.extend(changed.iter().map(|(def, _)| graph.id(labels.name(def.0))));
            update.changed_to(changed)?;
            (prev.inputs, Some(prev.products))
        } else {
            let inputs = nodes
                .par_iter()
                .with_min_len(32)
                .map(|(name, _)| {
                    Input::read(name, graph, release, &tools)
                        .map(|input| (Definition(labels.id(name)), Arc::new(input)))
                })
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            if incremental::epoch().is_some() && !compdb {
                update.changed_to(inputs.clone())?;
                (inputs, None)
            } else {
                update.changed_to(inputs)?;
                (Vec::new(), None)
            }
        };

        // Dynamic actions must validate their own depfiles or invoke the
        // underlying tool, even if every declared input is unchanged.
        // Keep verification parallel even when only a few large SDK trees need checking.
        let (dynamic, verified): (Vec<_>, Vec<_>) = nodes
            .into_par_iter()
            .filter_map(|(name, r)| {
                use rayon::iter::Either;
                match &r.kind {
                    _ if !r.after.is_empty() || r.kind.is_signing() => {}
                    Kind::Genrule { out, .. } => {
                        if let Some(hit) = cache::verify_generated(name, out) {
                            return Some(Either::Right((name.clone(), hit)));
                        }
                    }
                    Kind::Filegroup
                    | Kind::UvWheel(_)
                    | Kind::UvSync(_)
                    | Kind::JsTask(_)
                    | Kind::ToolBuild { .. } => {}
                    kind if kind.cc().is_some() || kind.cargo().is_some() => {}
                    _ => return None,
                }
                Some(Either::Left(Build(labels.id(name))))
            })
            .partition_map(std::convert::identity);
        cache::begin_execution(verified);
        let mut pending = Vec::new();
        if prior_products.is_some() && (!dirty.is_empty() || !dynamic.is_empty()) {
            dirty.extend(dynamic.iter().map(|b| graph.id(labels.name(b.0))));
            let affected = graph.reachable(dirty.into_iter(), petgraph::Incoming);
            pending.extend(graph.roots.iter().enumerate().filter_map(|(i, name)| {
                affected[graph.id(graph.actual(name)).index()].then_some(i)
            }));
        }
        update.changed(dynamic)?;
        let tx = update.commit().await;
        drop(prepare);
        let execute = trace::span("phase", "execution");
        if compdb {
            cc::database(graph, &tx, release).await?;
            return Ok(vec![]);
        }
        let products = if let Some(mut products) = prior_products {
            execute.record(
                "reason",
                format!(
                    "reused {} of {} roots",
                    roots.len() - pending.len(),
                    roots.len()
                )
                .as_str(),
            );
            if !pending.is_empty() {
                let selected = pending.iter().map(|&i| roots[i]).collect::<Vec<_>>();
                let rebuilt = build_keys(&mut tx.ctx(), &selected).await?;
                for (i, product) in pending.into_iter().zip(rebuilt) {
                    products[i] = product;
                }
            }
            products
        } else {
            build_keys(&mut tx.ctx(), &roots).await?
        };
        if !inputs.is_empty() {
            self.previous = Some(Previous {
                inputs,
                roots,
                products: products.clone(),
            });
        }
        Ok(products)
    }
}

// A Cargo invocation has a single snapshot. The final rustc command consumes the
// artifacts in declaration order even when independent keys finish out of order.
#[derive(Clone, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[display("{self:?}")]
#[pagable_typetag(DiceKeyDyn)]
enum CargoInput {
    Native(Cpp),
    Resource(Asset),
}

#[async_trait]
impl Key for CargoInput {
    type Value = Result<PathBuf, String>;
    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let job = self.clone();
        scheduler::dispatch(move || match job {
            Self::Native(c) => cpp(&c),
            Self::Resource(a) => asset(&a),
        })
        .await
        .map_err(|e| format!("{e:#}"))
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
    fn equality_behavior() -> EqualityBehavior<Self::Value> {
        EqualityBehavior::Compare(PartialEq::eq)
    }
    fn value_serialize() -> impl ValueSerialize<Value = Self::Value> {
        NoValueSerialize::new()
    }
}

pub async fn cargo_inputs(project: &Project) -> Result<Vec<PathBuf>> {
    let engine = Engine::new().await;
    let tx = engine.dice.updater(engine.branch).commit().await;
    let jobs = project
        .cpp
        .iter()
        .cloned()
        .map(CargoInput::Native)
        .chain(project.assets.values().cloned().map(CargoInput::Resource))
        .collect::<Vec<_>>();
    tx.ctx()
        .compute_join(jobs, async |ctx, job| {
            ctx.compute(&job).await?.clone().map_err(anyhow::Error::msg)
        })
        .await
        .into_iter()
        .collect()
}
