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
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize, Deserialize)]
pub struct Product {
    pub path: PathBuf,
    in_package: bool,
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

impl Product {
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            in_package: false,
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
    pub fn invoke(&self, name: &str, args: impl IntoIterator<Item = String>) -> Result<()> {
        let mut cmd = Command::new(&self.path);
        if self.in_package {
            cmd.current_dir(Path::new(".").join(package(name)));
        }
        run(cmd.envs(&self.env).args(&self.args).args(args))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Allocative, Serialize)]
struct Input {
    rule: Rule,
    exe: PathBuf,
    fingerprint: String,
    release: bool,
    ts: PathBuf,
    includes: Vec<PathBuf>,
}

pub fn tool_index(tool: &str) -> Option<usize> {
    tool.strip_prefix("{dep:")?.strip_suffix('}')?.parse().ok()
}

impl Input {
    fn read(name: &str, graph: &Graph, release: bool, ts: &Path, ts_id: &str) -> Result<Self> {
        let pkg = Path::new(package(name));
        let mut rule = graph.nodes[name].clone();
        let mut includes = vec![];
        if rule.kind.cc().is_some() {
            includes = cc::resolve(&mut rule, graph)?;
        }
        let tool = match &rule.kind {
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
        let (exe, tool_hash) = if let Some(idx) = tool_index(tool) {
            ensure!(idx < rule.deps.len(), "invalid tool reference for {name}");
            (PathBuf::new(), ts_id.into())
        } else if tool == "tsrs" {
            (ts.into(), ts_id.into())
        } else {
            let path = if tool.contains('/') {
                std::path::absolute(pkg.join(tool))?
            } else {
                find(tool)?
            };
            let digest = hash(&path)?;
            (path, digest)
        };
        let headers = rule.kind.cc().map_or(&[][..], |c| c.hdrs.as_slice());
        let files = rule
            .srcs
            .iter()
            .chain(headers)
            .map(|s| hash(&pkg.join(s)))
            .collect::<Result<Vec<_>>>()?;
        let fingerprint = key((files, tool_hash, env::var("ANVIX_CACHE_SALT").ok()))?;
        Ok(Self {
            rule,
            exe,
            fingerprint,
            release,
            ts: ts.into(),
            includes,
        })
    }

    fn execute(&self, name: &str, deps: &[PathBuf]) -> Result<Product> {
        let _target = trace::span("target", name);
        let pkg = Path::new(".").join(package(name));
        let expand = |args: &[String], dir: Option<(&Path, &Path)>| -> Result<Vec<String>> {
            args.iter()
                .map(|arg| {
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
                        value = value
                            .replace("{out}", &dest.to_string_lossy())
                            .replace("{dir}", &dir.to_string_lossy());
                    }
                    for (i, path) in deps.iter().enumerate() {
                        value = value.replace(&format!("{{dep:{i}}}"), &path.to_string_lossy());
                        if let Some(parent) = path.parent() {
                            value = value
                                .replace(&format!("{{depdir:{i}}}"), &parent.to_string_lossy());
                        }
                    }
                    for (i, path) in self.rule.srcs.iter().enumerate() {
                        value = value.replace(&format!("{{src:{i}}}"), path);
                    }
                    ensure!(
                        !value.contains("{src:")
                            && !value.contains("{dep:")
                            && !value.contains("{depdir:"),
                        "invalid input in {arg}"
                    );
                    Ok(value)
                })
                .collect()
        };
        let environment = |values: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>> {
            values
                .iter()
                .map(|(k, v)| Ok((k.clone(), expand(std::slice::from_ref(v), None)?.remove(0))))
                .collect()
        };
        let tool_path = |tool: &str| tool_index(tool).map_or(&self.exe, |idx| &deps[idx]);
        let path = match &self.rule.kind {
            Kind::ToolBuild {
                tool,
                args,
                env,
                out,
                ..
            } => {
                let mut cmd = Command::new(tool_path(tool));
                cmd.current_dir(&pkg).envs(environment(env)?);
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
                    path: tool_path(tool).clone(),
                    args: expand(args, None)?,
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
                let id = key((
                    "target-v3",
                    name,
                    input,
                    deps,
                    env::consts::OS,
                    env::consts::ARCH,
                ))?;
                cache::generated(name, &id, out, publish, |dir| {
                    let dir = dir.canonicalize()?;
                    let dest = dir.join(out);
                    if args.iter().any(|s| s.contains("{out}")) {
                        fs::create_dir_all(dest.parent().unwrap())?;
                    }
                    run(Command::new(tool_path(tool))
                        .current_dir(&pkg)
                        .env("TSRS", &self.ts)
                        .envs(environment(env)?)
                        .args(expand(args, Some((&dir, &dest)))?))
                })?
            }
            Kind::UvRun(opts) | Kind::UvTest(opts) | Kind::UvSync(opts) | Kind::UvWheel(opts) => {
                let env: BTreeMap<_, _> = deps
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (format!("ANVIX_DEP_{i}"), p.display().to_string()))
                    .collect();
                let mut cmd = Command::new(&self.exe);
                cmd.envs(&env);
                match self.rule.kind {
                    Kind::UvWheel(_) => uv::wheel(name, cmd, opts)?,
                    Kind::UvSync(_) => uv::sync(cmd, opts)?,
                    _ => {
                        return Ok(Product {
                            in_package: true,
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
        tokio::task::spawn_blocking(move || input.execute(&name, &deps)).await?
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
    pub async fn build(
        &self,
        graph: &Graph,
        release: bool,
        ts: &Path,
        compdb: bool,
    ) -> Result<Vec<Product>> {
        let prepare = trace::span("phase", "inputs and invalidation");
        let mut inputs = vec![];
        for name in graph.nodes.keys() {
            inputs.push((
                Definition(name.clone()),
                Input::read(name, graph, release, ts, &graph.compiler)?,
            ));
        }
        let mut update = self.dice.updater(self.branch);
        update.changed_to(inputs)?;
        // Discover undeclared transitive headers through the compiler and let
        // Cargo re-check its own dynamic inputs on each watch iteration.
        cache::begin_verification();
        let dynamic = graph
            .nodes
            .iter()
            .filter(|(name, r)| {
                matches!(&r.kind, Kind::Genrule {out,..} if cache::dirty(name,out))
                    || r.kind.cc().is_some()
                    || r.kind.cargo().is_some()
                    || matches!(
                        r.kind,
                        Kind::UvWheel(_) | Kind::UvSync(_) | Kind::ToolBuild { .. }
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
        build_many(&mut tx.ctx(), &graph.roots).await
    }
}

// A Cargo invocation has a single snapshot. The final rustc command consumes the
// artifacts in declaration order even when independent keys finish out of order.
#[derive(Clone, Debug, Display, Eq, PartialEq, Hash, Allocative, Pagable)]
#[display("{self:?}")]
#[pagable_typetag(DiceKeyDyn)]
enum CargoInput {
    Native(Cpp),
    Resource(Asset, PathBuf),
}

#[async_trait]
impl Key for CargoInput {
    type Value = Result<PathBuf, String>;
    async fn compute(&self, _: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let job = self.clone();
        tokio::task::spawn_blocking(move || match job {
            Self::Native(c) => cpp(&c),
            Self::Resource(a, ts) => asset(&a, &ts),
        })
        .await
        .map_err(|e| e.to_string())?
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

pub async fn cargo_inputs(project: &Project, ts: &Path) -> Result<Vec<PathBuf>> {
    let engine = Engine::new().await;
    let tx = engine.dice.updater(engine.branch).commit().await;
    let jobs = project
        .cpp
        .iter()
        .cloned()
        .map(CargoInput::Native)
        .chain(
            project
                .assets
                .values()
                .cloned()
                .map(|a| CargoInput::Resource(a, ts.to_owned())),
        )
        .collect::<Vec<_>>();
    tx.ctx()
        .compute_join(jobs, async |ctx, job| {
            ctx.compute(&job).await?.clone().map_err(anyhow::Error::msg)
        })
        .await
        .into_iter()
        .collect()
}
