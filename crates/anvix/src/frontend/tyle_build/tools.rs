//! Tool adapters build ordinary command nodes. No command runs during analysis.
use super::*;
use providers::Attributes;

#[derive(Tyle)]
pub(super) enum BuildTool {
    Go(String),
    Zig(String),
    Dart(String),
    Java(String),
    Dotnet { project: String, assembly: String },
    Proto,
    Lisette { target: Option<String> },
}

#[derive(Tyle)]
pub(super) enum TestTool {
    Go(String),
    Zig(String),
    Dart,
    Dotnet(String),
    Lisette(Option<String>),
    LisetteCheck {
        target: Option<String>,
        deny_warnings: bool,
    },
}

#[derive(Tyle)]
pub(super) enum BashSource {
    Script(String),
    File(String),
}

#[derive(Tyle)]
pub(super) enum BashAction {
    Run,
    Test(bool),
    Step,
    Build { out: String, package: bool },
    Generate { out: String, package: bool },
}

#[derive(Tyle)]
pub(super) enum Tool {
    Binary(BuildTool),
    Test(TestTool),
    LisetteLibrary(Option<String>),
    UnsafeBash {
        source: BashSource,
        action: BashAction,
    },
}

pub(super) fn sdk(public: bool) -> String {
    declarations!(public; BuildTool, TestTool, BashSource, BashAction, Tool)
}

fn lisette_flags(args: &mut Vec<String>, flags: Vec<String>, binary: bool) -> Result<()> {
    let mut words = vec![];
    for flag in flags {
        ensure!(
            !matches!(flag.split('=').next(), Some("-o" | "--o")),
            "Lisette output is managed by Anvix"
        );
        words.push(format!("'{}'", flag.replace('\'', "'\"'\"'")));
    }
    if binary {
        words.push("-o {out:posix}".into());
    }
    if !words.is_empty() {
        args.extend(["--go-flags".into(), words.join(" ")]);
    }
    Ok(())
}

impl Tool {
    pub(super) fn lower<'a>(
        self,
        ctx: &BuildContext,
        name: &'a str,
        flags: Vec<String>,
        inputs: Inputs<'_>,
        attrs: &mut Attributes,
    ) -> Result<RuleParts<'a>> {
        let inputs = inputs.lower(name, vec![], false, attrs)?;
        let mut srcs = inputs.sources;
        let deps = inputs.deps;
        let env = inputs.env;
        let mut out = Some(Arc::from(name));
        let mut executable = true;
        let mut launcher = vec![];
        let mut test = matches!(self, Self::Test(_));
        let mut manual = false;
        let mut package = false;
        let mut generate = false;
        let mut run = false;
        let mut args = Vec::<String>::new();
        let tool = match self {
            Self::Binary(BuildTool::Go(pkg)) => {
                args.push("build".into());
                args.extend(flags);
                args.extend(["-o".into(), "{out}".into(), pkg]);
                "go"
            }
            Self::Binary(BuildTool::Zig(entry)) => {
                args.extend(["build-exe".into(), entry]);
                args.extend(flags);
                args.push("-femit-bin={out}".into());
                "zig"
            }
            Self::Binary(BuildTool::Dart(entry)) => {
                args.extend(["compile".into(), "exe".into(), entry]);
                args.extend(flags);
                args.extend(["-o".into(), "{out}".into()]);
                "dart"
            }
            Self::Binary(BuildTool::Java(class)) => {
                args.extend(["-d".into(), "{dir}".into()]);
                args.extend(flags);
                args.push("{srcs}".into());
                out = Some(format!("{}.class", class.replace('.', "/")).into());
                launcher = vec!["java".into(), "-cp".into(), "{dir}".into(), class];
                "javac"
            }
            Self::Binary(BuildTool::Dotnet { project, assembly }) => {
                ensure!(!assembly.is_empty(), "missing .NET assembly");
                args.extend([
                    "build".into(),
                    project,
                    "-c".into(),
                    "{configuration}".into(),
                    "-o".into(),
                    "{dir}".into(),
                ]);
                args.extend(flags);
                out = Some(format!("{assembly}.dll").into());
                launcher = vec!["dotnet".into(), "{out}".into()];
                "dotnet"
            }
            Self::Binary(BuildTool::Proto) => {
                args.extend([
                    "--include_imports".into(),
                    "--descriptor_set_out={out}".into(),
                ]);
                args.extend(flags);
                args.push("{srcs}".into());
                out = Some(format!("{name}.pb").into());
                executable = false;
                "protoc"
            }
            Self::Test(TestTool::Go(pkg)) => {
                args.push("test".into());
                args.extend(flags);
                args.push(pkg);
                "go"
            }
            Self::Test(TestTool::Zig(entry)) => {
                args.extend(["test".into(), entry]);
                args.extend(flags);
                "zig"
            }
            Self::Test(TestTool::Dart) => {
                args.push("test".into());
                args.extend(flags);
                "dart"
            }
            Self::Test(TestTool::Dotnet(project)) => {
                args.extend([
                    "test".into(),
                    project,
                    "-c".into(),
                    "{configuration}".into(),
                ]);
                args.extend(flags);
                "dotnet"
            }
            Self::UnsafeBash { source, action } => {
                executable = false;
                out = match action {
                    BashAction::Run => {
                        run = true;
                        None
                    }
                    BashAction::Test(m) => {
                        test = true;
                        manual = m;
                        None
                    }
                    BashAction::Step => None,
                    BashAction::Build { out, package: p } => {
                        package = p;
                        Some(out.into())
                    }
                    BashAction::Generate { out, package: p } => {
                        package = p;
                        generate = true;
                        Some(out.into())
                    }
                };
                let (file, script) = match source {
                    BashSource::File(file) => {
                        ensure!(!file.is_empty() && file != "-", "expected a Bash file");
                        srcs.push(file.clone());
                        (
                            Some(file),
                            "exec \"$BASH\" -euo pipefail -- \"$@\"".to_owned(),
                        )
                    }
                    BashSource::Script(script) => (None, script),
                };
                args.extend(["-euo".into(), "pipefail".into()]);
                if out.is_some() || file.is_none() {
                    let prefix = if out.is_some() {
                        "export ANVIX_OUT=\"$1\"\nshift\n"
                    } else {
                        ""
                    };
                    args.extend([
                        "-c".into(),
                        "--".into(),
                        format!("{{literal}}{prefix}{script}"),
                        format!("{{literal}}{name}"),
                    ]);
                    if out.is_some() {
                        args.push("{out}".into());
                    }
                } else {
                    args.push("--".into());
                }
                if let Some(path) = &file {
                    args.push(format!("{{literal}}{path}"));
                }
                attrs.unsafe_bash = Some(Box::new(graph::BashSource { file }));
                args.extend(flags);
                "bash"
            }
            lisette => {
                if srcs.is_empty() {
                    srcs.push("lisette.toml".into());
                    srcs.extend(files::glob(
                        Path::new(&ctx.package),
                        vec!["src/**/*.lis".into()],
                        vec![],
                    )?);
                }
                let mut deny = false;
                let (op, target) = match lisette {
                    Self::Binary(BuildTool::Lisette { target }) => {
                        let windows = target
                            .as_deref()
                            .map_or(ctx.host_os == "windows", |t| t.starts_with("windows/"));
                        if windows && !name.ends_with(".exe") {
                            out = Some(format!("{name}.exe").into());
                        }
                        ("build", target)
                    }
                    Self::LisetteLibrary(target) => {
                        out = None;
                        executable = false;
                        ("build", target)
                    }
                    Self::Test(TestTool::LisetteCheck {
                        target,
                        deny_warnings,
                    }) => {
                        deny = deny_warnings;
                        ("check", target)
                    }
                    Self::Test(TestTool::Lisette(filter)) => {
                        args.extend(["test".into(), ".".into()]);
                        if let Some(filter) = filter {
                            args.extend(["--filter".into(), filter]);
                        }
                        ("test", None)
                    }
                    _ => unreachable!(),
                };
                if op != "test" {
                    args.extend([op.into(), ".".into()]);
                }
                if let Some(t) = target {
                    args.extend(["--target".into(), t]);
                }
                if deny {
                    args.extend(["--deny".into(), "warnings".into()]);
                }
                if op == "check" {
                    ensure!(flags.is_empty(), "Lisette check does not accept Go flags");
                } else {
                    lisette_flags(&mut args, flags, !test && executable)?;
                }
                "lis"
            }
        };
        let tool = Arc::from(tool);
        let kind = if generate {
            Kind::Genrule {
                tool,
                args: args.into(),
                out: out.context("missing generated file")?,
                package,
                publish: vec![],
                env,
            }
        } else if run {
            Kind::CommandRun {
                tool,
                args: Arc::new(args),
                env,
            }
        } else if test {
            Kind::CommandTest {
                tool,
                args: Arc::new(args),
                manual,
                env,
            }
        } else {
            Kind::ToolBuild {
                tool,
                args: Arc::new(args),
                out,
                package,
                executable,
                launcher,
                env,
            }
        };
        Ok((name, srcs, deps, kind))
    }
}
