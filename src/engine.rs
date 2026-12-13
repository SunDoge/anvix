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

#[derive(Clone, Debug, PartialEq, Eq, Allocative)]
pub struct Product {
    pub path: PathBuf,
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

impl Product {
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            args: vec![],
            env: BTreeMap::new(),
        }
    }
    pub fn test(&self, name: &str) -> Result<()> {
        run(Command::new(&self.path)
            .current_dir(Path::new(".").join(package(name)))
            .envs(&self.env)
            .args(&self.args))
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

fn tool_index(tool: &str) -> Option<usize> {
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
            Kind::Genrule { tool, .. } | Kind::CommandTest { tool, .. } => tool.as_str(),
            Kind::CargoBinary { .. } => "cargo",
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
        let pkg = Path::new(".").join(package(name));
        let expand = |args: &[String], dir: Option<(&Path, &Path)>| -> Result<Vec<String>> {
            args.iter()
                .map(|arg| {
                    let mut value =
                        arg.replace("{profile}", if self.release { "release" } else { "dev" });
                    if let Some((dir, dest)) = dir {
                        value = value
                            .replace("{out}", &dest.to_string_lossy())
                            .replace("{dir}", &dir.to_string_lossy());
                    }
                    for (i, path) in deps.iter().enumerate() {
                        value = value.replace(&format!("{{dep:{i}}}"), &path.to_string_lossy());
                    }
                    for (i, path) in self.rule.srcs.iter().enumerate() {
                        value = value.replace(&format!("{{src:{i}}}"), path);
                    }
                    ensure!(
                        !value.contains("{src:") && !value.contains("{dep:"),
                        "invalid input in {arg}"
                    );
                    Ok(value)
                })
                .collect()
        };
        let tool_path = |tool: &str| tool_index(tool).map_or(&self.exe, |idx| &deps[idx]);
        let path = match &self.rule.kind {
            Kind::CommandTest {
                tool, args, env, ..
            } => {
                return Ok(Product {
                    path: tool_path(tool).clone(),
                    args: expand(args, None)?,
                    env: env.clone(),
                });
            }
            Kind::Genrule {
                tool,
                args,
                out,
                env,
            } => {
                let id = key(("target-v2", name, self, deps))?;
                action(name, &id, out, |dir| {
                    let dir = dir.canonicalize()?;
                    let dest = dir.join(out);
                    if args.iter().any(|s| s.contains("{out}")) {
                        fs::create_dir_all(dest.parent().unwrap())?;
                    }
                    run(Command::new(tool_path(tool))
                        .current_dir(&pkg)
                        .env("TSRS", &self.ts)
                        .envs(env)
                        .args(expand(args, Some((&dir, &dest)))?))
                })?
            }
            Kind::CargoBinary {
                bin,
                manifest,
                locked,
            } => {
                let bin = bin.as_ref().unwrap_or(&self.rule.name);
                let mut cmd = Command::new(&self.exe);
                cmd.current_dir(&pkg).args([
                    "build",
                    "--bin",
                    bin,
                    "--message-format=json-render-diagnostics",
                ]);
                if *locked {
                    cmd.arg("--locked");
                }
                if self.release {
                    cmd.arg("--release");
                }
                if let Some(m) = manifest {
                    cmd.arg("--manifest-path").arg(m);
                }
                for (i, dep) in deps.iter().enumerate() {
                    cmd.env(format!("ANVIX_DEP_{i}"), dep);
                }
                // Cargo owns crate/build.rs/proc-macro freshness. Never skip it
                // based solely on srcs. Snapshot its reported executable so later
                // Cargo invocations cannot overwrite a downstream action input.
                let binary = cargo_artifact(&mut cmd, bin)?;
                let id = key(("cargo-v1", name, bin, self.release, hash(&binary)?))?;
                action(name, &id, bin, |dir| {
                    fs::copy(&binary, dir.join(bin))?;
                    Ok(())
                })?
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
        let dynamic = graph
            .nodes
            .iter()
            .filter(|(_, r)| r.kind.cc().is_some() || matches!(r.kind, Kind::CargoBinary { .. }))
            .map(|(n, _)| Build(n.clone()))
            .collect::<Vec<_>>();
        update.changed(dynamic)?;
        let tx = update.commit().await;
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
