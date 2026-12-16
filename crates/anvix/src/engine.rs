use super::*;
use allocative::Allocative;
use async_trait::async_trait;
use derive_more::Display;
use dice::{
    BranchId, CancellationContext, DetectCycles, Dice, DiceComputations, DiceKeyDyn,
    EqualityBehavior, InjectedKey, Key, NoValueSerialize, ValueSerialize,
};
use graph::{Graph, Kind, Rule, package};
use pagable::{Pagable, pagable_typetag};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock};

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
            let dir = self
                .path
                .ancestors()
                .nth(Path::new(out).components().count())
                .context("missing artifact root")?;
            self.args = params
                .iter()
                .map(|s| {
                    s.replace("{dir}", &dir.to_string_lossy())
                        .replace("{out}", &self.path.to_string_lossy())
                })
                .collect();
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

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize)]
struct Input {
    rule: Rule,
    exe: PathBuf,
    fingerprint: String,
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

// A scan can be larger than the shared fingerprint LRU. Revalidate stamps
// in parallel (including mmap writes and symlink targets), and update only
// changed digests. Keep the same ordered action key as the scalar path.
struct Batch {
    entries: Vec<([u8; 56], blake3::Hash)>,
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
            entries[i] = (
                fingerprint::stamp(&meta),
                fingerprint::digest(&path, &meta)?,
            );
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
            entries.push((
                fingerprint::stamp(&meta),
                fingerprint::digest(&path, &meta)?,
            ));
        }
    }
    let files: Vec<_> = entries.iter().map(|(_, hash)| hash.to_string()).collect();
    let digest = key("inputs", (files, tool, salt))?;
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

impl Input {
    fn read(name: &str, graph: &Graph, release: bool) -> Result<Self> {
        let pkg = Path::new(package(name));
        let mut rule = graph.action_rule(name);
        let mut includes = vec![];
        if rule.kind.cc().is_some() {
            includes = cc::resolve(&mut rule, graph)?;
        }
        let tool = match &rule.kind {
            Kind::Filegroup => "",
            Kind::JsTask(script) => &script.manager,
            Kind::Genrule { tool, .. }
            | Kind::CommandTest { tool, .. }
            | Kind::CommandRun { tool, .. }
            | Kind::ToolBuild { tool, .. } => tool.as_str(),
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
        let mut managed = BTreeMap::new();
        let (exe, tool_hash) = if matches!(rule.kind, Kind::Filegroup) {
            (PathBuf::new(), String::new())
        } else if let Some(idx) = tool_index(tool) {
            ensure!(idx < rule.deps.len(), "invalid tool reference for {name}");
            (PathBuf::new(), String::new())
        } else if let Kind::Genrule { tool, args, .. } = &rule.kind
            && matches!(tool.as_str(), archive::TOOL | archive::BUNDLE)
        {
            let (exe, digest) = packaging::backend(archive::required_tool(args)?)?;
            // A chmod alone changes the executable permissions in the package.
            let modes = rule
                .srcs
                .iter()
                .filter(|s| !s.starts_with("//"))
                .map(|s| fs::metadata(pkg.join(s)).map(|m| platform::mode(&m)))
                .collect::<std::io::Result<Vec<_>>>()?;
            (exe, key("modes", (digest, modes))?)
        } else if let Kind::Genrule { tool, args, .. } = &rule.kind
            && tool == runtime_libs::TOOL
        {
            packaging::backend(runtime_libs::required_tool(args)?)?
        } else if let Kind::Genrule { args, .. } = &rule.kind
            && rule.kind.is_signing()
        {
            packaging::backend(Some(signing::tool(args)?))?
        } else if tool == "tsrs" {
            (env::current_exe()?, toolchain::compiler_fingerprint()?)
        } else {
            let path = if tool.contains('/') {
                std::path::absolute(pkg.join(tool))?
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
            if tool == "go" && !managed.is_empty() {
                managed.insert("GOTOOLCHAIN".into(), "local".into());
            }
            let mut digest = graph.workspace.identity(tool, hash(&path)?)?;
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
                managed.insert("GOTOOLCHAIN".into(), "local".into());
                digest = key(
                    "go-tool",
                    (digest, graph.workspace.identity("go", hash(&go)?)?),
                )?;
            }
            (path, digest)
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
            let files = rule
                .srcs
                .iter()
                .chain(headers)
                .filter(|s| !s.starts_with("//"))
                .map(|s| hash(&pkg.join(s)))
                .collect::<Result<Vec<_>>>()?;
            key("inputs", (files, tool_hash, salt))?
        };
        let remote = match rule.kind {
            Kind::JsTask(_) | Kind::Genrule { .. } => graph.workspace.remote.clone(),
            _ => None,
        };
        Ok(Self {
            remote,
            rule,
            exe,
            fingerprint,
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
        let expand = |args: &[String], dir: Option<(&Path, &Path)>| -> Result<Vec<String>> {
            let mut expanded = Vec::new();
            for arg in args {
                if arg == "{srcs}" {
                    expanded.extend(sources.iter().cloned());
                    continue;
                }
                let mut value = arg
                    .replace(
                        "{configuration}",
                        if self.release { "Release" } else { "Debug" },
                    )
                    .replace("{profile}", if self.release { "release" } else { "dev" });
                if let Some(cross) = &self.rule.cross {
                    value = value.replace("{target}", &cross.target);
                }
                if let Some((dir, dest)) = dir {
                    if value.contains("{out:posix}") {
                        // Nested word lists (lis --go-flags) need one quoted output argument.
                        let quoted = dest.to_string_lossy().replace('\'', "'\\''");
                        value = value.replace("{out:posix}", &format!("'{quoted}'"));
                    }
                    value = value
                        .replace("{out}", &dest.to_string_lossy())
                        .replace("{dir}", &dir.to_string_lossy());
                }
                for (i, path) in deps.iter().enumerate() {
                    value = value.replace(&format!("{{dep:{i}}}"), &path.to_string_lossy());
                    if let Some(parent) = path.parent() {
                        value =
                            value.replace(&format!("{{depdir:{i}}}"), &parent.to_string_lossy());
                    }
                }
                for (i, path) in sources.iter().enumerate() {
                    value = value.replace(&format!("{{src:{i}}}"), path);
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
                    v != "{srcs}",
                    "{{srcs}} can only expand in an argument list"
                );
                env.insert(k.clone(), expand(std::slice::from_ref(v), None)?.remove(0));
            }
            Ok(env)
        };
        let tool_path = |tool: &str| tool_index(tool).map_or(&self.exe, |idx| &deps[idx]);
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
                    if script.manager == "npm" {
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
                cmd.args(toolchain::prefix(tool))
                    .current_dir(&pkg)
                    .envs(environment(env)?);
                if let Some(out) = out {
                    let temp = tempfile::tempdir_in(".anvix")?;
                    let dir = temp.path().canonicalize()?;
                    let dest = dir.join(out);
                    fs::create_dir_all(dest.parent().unwrap())?;
                    run(cmd.args(expand(args, Some((&dir, &dest)))?))?;
                    cache::snapshot(name, out, &dir)?
                } else {
                    run(cmd.args(expand(args, None)?))?;
                    pkg.canonicalize()?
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
                    args: toolchain::prefix(tool)
                        .iter()
                        .map(|s| s.to_string())
                        .chain(expand(args, None)?)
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
            } => {
                if self.rule.kind.is_signing() {
                    progress::action(progress::Action::Run, name);
                    return signing::build(run, args, &sources, &pkg, &self.exe, out)
                        .map(Product::file);
                }
                let mut input = self.clone();
                // Changing the published subset does not change the tool invocation.
                if let Kind::Genrule { publish, .. } = &mut input.rule.kind {
                    publish.clear();
                }
                // A profile-independent SDK can be shared by debug and release.
                if !args
                    .iter()
                    .chain(env.values())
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
                    ("portable-genrule-v2", portable.as_slice())
                } else {
                    ("target-v3", deps)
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
                    let dir = dir.canonicalize()?;
                    let dest = dir.join(out);
                    if tool == runtime_libs::TOOL {
                        return runtime_libs::build(run, args, deps, &self.exe, &dest);
                    }
                    if matches!(tool.as_str(), archive::TOOL | archive::BUNDLE) {
                        return archive::build(run, args, &sources, &pkg, &self.exe, &dest);
                    }
                    if args.iter().any(|s| s.contains("{out}")) {
                        fs::create_dir_all(dest.parent().unwrap())?;
                    }
                    run(Command::new(tool_path(tool))
                        .current_dir(&pkg)
                        .args(toolchain::prefix(tool))
                        .envs(environment(env)?)
                        .args(expand(args, Some((&dir, &dest)))?))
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
                let links = deps
                    .iter()
                    .filter(|p| {
                        matches!(
                            p.extension().and_then(|e| e.to_str()),
                            Some("a" | "so" | "o")
                        )
                    })
                    .collect::<Vec<_>>();
                cargo::build(
                    name,
                    opts,
                    self.release,
                    cmd,
                    &links,
                    &self.fingerprint,
                    self.rule.cross.as_ref().is_some_and(|c| c.zig),
                )?
            }
            _ => cc::build(name, &self.rule, &self.includes, deps, self.release)?,
        };
        Ok(Product::file(path))
    }
}

#[derive(Clone, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[pagable_typetag(DiceKeyDyn)]
struct Definition(String);

impl InjectedKey for Definition {
    type Value = Input;
    fn equality_behavior() -> EqualityBehavior<Input> {
        EqualityBehavior::Compare(PartialEq::eq)
    }
    fn value_serialize() -> impl ValueSerialize<Value = Input> {
        NoValueSerialize::new()
    }
}

#[derive(Clone, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[pagable_typetag(DiceKeyDyn)]
struct Build(String);

pub async fn build_many(ctx: &mut DiceComputations<'_>, names: &[String]) -> Result<Vec<Product>> {
    ctx.compute_join(names, async |ctx, name| {
        let result = ctx.compute(&Build(name.clone())).await?;
        result.clone().map_err(anyhow::Error::msg)
    })
    .await
    .into_iter()
    .collect()
}

impl Build {
    async fn build(&self, ctx: &mut DiceComputations<'_>) -> Result<Product> {
        let input = ctx.compute(&Definition(self.0.clone())).await?.clone();
        let deps = build_many(ctx, &input.rule.deps)
            .await?
            .into_iter()
            .map(|p| p.path)
            .collect::<Vec<_>>();
        let name = self.0.clone();
        scheduler::dispatch(move || input.execute(&name, &deps)).await
    }
}

#[async_trait]
impl Key for Build {
    type Value = Result<Product, String>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        self.build(ctx)
            .await
            .map_err(|e| format!("{}: {e:#}", self.0))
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

pub struct Engine {
    dice: Arc<Dice>,
    branch: BranchId,
}

impl Engine {
    pub async fn new() -> Self {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let branch = dice.new_root().await;
        Self { dice, branch }
    }
    pub async fn build(&self, graph: &Graph, release: bool, compdb: bool) -> Result<Vec<Product>> {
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
                    .flat_map(Rule::artifact_deps),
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
        let inputs = nodes
            .par_iter()
            .with_min_len(32)
            .map(|(name, _)| {
                Input::read(name, graph, release).map(|input| (Definition((*name).clone()), input))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        let mut update = self.dice.updater(self.branch);
        update.changed_to(inputs)?;
        // Dynamic actions must validate their own depfiles or invoke the
        // underlying tool, even if every declared input is unchanged.
        cache::begin_verification();
        // Even a small graph can have several independent SDK trees with
        // thousands of files. Let the shared pool split their verification.
        let dynamic = nodes
            .into_par_iter()
            .filter(|(name, r)| {
                r.kind.is_signing()
                    || matches!(&r.kind, Kind::Genrule {out,..} if cache::dirty(name,out))
                    || matches!(r.kind, Kind::Filegroup)
                    || r.kind.cc().is_some()
                    || r.kind.cargo().is_some()
                    || matches!(
                        r.kind,
                        Kind::UvWheel(_)
                            | Kind::UvSync(_)
                            | Kind::JsTask(_)
                            | Kind::ToolBuild { .. }
                    )
            })
            .map(|(n, _)| Build(n.clone()))
            .collect::<Vec<_>>();
        update.changed(dynamic)?;
        let tx = update.commit().await;
        drop(prepare);
        let _execute = trace::span("phase", "execution");
        if compdb {
            cc::database(graph, &tx, release).await?;
            return Ok(vec![]);
        }
        let roots: Vec<_> = graph
            .roots
            .iter()
            .map(|name| graph.actual(name).to_owned())
            .collect();
        build_many(&mut tx.ctx(), &roots).await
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
