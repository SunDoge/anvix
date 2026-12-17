//! Typed, declarative BUILD.tyl frontend. The VM returns data and has no host imports.
use super::*;
use crate::{cli::TyleCommand, graph::Kind};
use tyle::{
    Module, Tyle, Vm,
    vm::{Frame, Slot},
};

#[derive(Tyle)]
struct BuildContext {
    package: String,
    host: String,
    target: String,
    release: bool,
    zig: bool,
}

#[derive(Tyle)]
enum Rule {
    WriteFile {
        name: String,
        out: String,
        content: String,
    },
    FileGroup {
        name: String,
        srcs: Vec<String>,
    },
    Alias {
        name: String,
        actual: String,
    },
    #[expect(clippy::enum_variant_names, reason = "Match the genRule SDK name")]
    GenRule {
        name: String,
        tool: String,
        args: Vec<String>,
        srcs: Vec<String>,
        deps: Vec<String>,
        out: String,
        package: bool,
    },
    CommandTest {
        name: String,
        tool: String,
        args: Vec<String>,
        srcs: Vec<String>,
        deps: Vec<String>,
    },
    CommandRun {
        name: String,
        tool: String,
        args: Vec<String>,
        srcs: Vec<String>,
        deps: Vec<String>,
    },
    CargoWorkspace {
        locked: bool,
    },
    CargoBinary {
        name: String,
        package: String,
        bin: String,
        locked: bool,
    },
}

impl Rule {
    fn lower(self) -> Result<graph::Rule> {
        let (name, srcs, deps, kind) = match self {
            Self::WriteFile { name, out, content } => (
                name,
                vec![],
                vec![],
                Kind::Genrule {
                    tool: "anvix:write-file".into(),
                    args: vec![content].into(),
                    out: out.into(),
                    env: Default::default(),
                    publish: vec![],
                    package: false,
                },
            ),
            Self::FileGroup { name, srcs } => (name, srcs, vec![], Kind::Filegroup),
            Self::Alias { name, actual } => (name, vec![], vec![actual], Kind::Alias),
            Self::GenRule {
                name,
                tool,
                args,
                srcs,
                deps,
                out,
                package,
            } => {
                ensure!(
                    !tool.is_empty() && !tool.starts_with("anvix:"),
                    "invalid GenRule tool {tool}"
                );
                (
                    name,
                    srcs,
                    deps,
                    Kind::Genrule {
                        tool: tool.into(),
                        args: args.into(),
                        out: out.into(),
                        env: Default::default(),
                        publish: vec![],
                        package,
                    },
                )
            }
            Self::CommandTest {
                name,
                tool,
                args,
                srcs,
                deps,
            } => (
                name,
                srcs,
                deps,
                Kind::CommandTest {
                    tool: tool.into(),
                    args: args.into(),
                    env: Default::default(),
                    manual: false,
                },
            ),
            Self::CommandRun {
                name,
                tool,
                args,
                srcs,
                deps,
            } => (
                name,
                srcs,
                deps,
                Kind::CommandRun {
                    tool: tool.into(),
                    args: args.into(),
                    env: Default::default(),
                },
            ),
            Self::CargoWorkspace { locked } => {
                let mut options = cargo::Options::default();
                options.locked = locked;
                (
                    "__cargo".into(),
                    vec![],
                    vec![],
                    Kind::CargoWorkspace(options),
                )
            }
            Self::CargoBinary {
                name,
                package,
                bin,
                locked,
            } => {
                let mut options = cargo::Options::default();
                options.locked = locked;
                options.package = Some(package);
                options.bin = Some(bin);
                (name, vec![], vec![], Kind::CargoBinary(options))
            }
        };
        Ok(graph::Rule {
            name,
            srcs,
            deps,
            kind,
            after: vec![],
            cross: None,
            visibility: None,
            native: None,
            unsafe_bash: None,
        })
    }
}

fn sdk() -> String {
    format!("{}\n{}\n", BuildContext::declaration(), Rule::declaration())
}

fn compile(path: &Path) -> Result<Module> {
    let body = fs::read_to_string(path)?;
    let mut source = sdk();
    let prefix = source.len();
    source.push_str(&body);
    Module::compile(source).map_err(|e| {
        let pos = e.span.start.saturating_sub(prefix);
        let before = body.get(..pos).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        anyhow::anyhow!(
            "{}:{line}:{column}: {} {}",
            path.display(),
            e.code,
            e.message
        )
    })
}

fn entry(module: &Module) -> Result<tyle::Callback<(BuildContext,), Vec<Rule>>> {
    module
        .function("build")
        .context("expected pub fn build(ctx: BuildContext) -> Array<Rule>")
}

pub fn command(command: TyleCommand) -> Result<()> {
    match command {
        TyleCommand::Sdk { lsp: false } => print!("{}", sdk()),
        TyleCommand::Sdk { lsp: true } => println!(
            "{}",
            serde_json::json!({"preludes":{"BUILD.tyl":sdk().trim_end()}})
        ),
        TyleCommand::Check { file } if file.file_name().is_some_and(|f| f == "BUILD.tyl") => {
            entry(&compile(&file)?)?;
        }
        TyleCommand::Check { file } => {
            let bytes = fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            Module::compile(bytes).with_context(|| format!("checking {}", file.display()))?;
        }
    }
    Ok(())
}

pub(super) fn load(
    package: &Path,
    cross: Option<&Cross>,
    release: bool,
) -> Result<Vec<graph::Rule>> {
    ensure!(
        !files::has_ts_graph(package),
        "both BUILD.ts and BUILD.tyl exist in the same package"
    );
    let path = package.join("BUILD.tyl");
    incremental::track(|state| {
        (!files::ignored(&path))
            .then_some(())
            .and_then(|_| state.file(&path))
    });
    let module = compile(&path)?;
    let build = entry(&module)?;
    let mut frames = [Frame::default(); 64];
    let count = module
        .slots_for_depth(frames.len())
        .context("Tyle frame size overflow")?;
    let mut slots = vec![Slot::default(); count.min(1 << 20)];
    let mut vm = Vm::new(&module, &mut slots, &mut frames);
    vm.runtime.link(&module)?;
    let host = anvix_runtime::host_triple();
    let ctx = BuildContext {
        package: package.to_str().context("invalid package path")?.to_owned(),
        target: cross.map_or_else(|| host.clone(), |c| c.target.clone()),
        host,
        release,
        zig: cross.is_some_and(|c| c.zig),
    };
    build
        .call(&mut vm, (ctx,), 1_000_000)?
        .into_iter()
        .map(Rule::lower)
        .collect()
}
