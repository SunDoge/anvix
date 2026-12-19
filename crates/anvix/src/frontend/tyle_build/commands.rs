use super::*;

#[derive(Tyle)]
pub(super) enum Artifact<'a> {
    Local(&'a str),
    Label(&'a str),
}

impl<'a> Artifact<'a> {
    fn label(&self) -> std::borrow::Cow<'a, str> {
        match *self {
            Self::Local(name) => format!(":{name}").into(),
            Self::Label(label) => label.into(),
        }
    }

    fn matches(&self, label: &str) -> bool {
        match *self {
            Self::Local(name) => label.strip_prefix(':') == Some(name),
            Self::Label(expected) => label == expected,
        }
    }
}

#[derive(Tyle)]
pub(super) enum Arg<'a> {
    Literal(&'a str),
    Input(Artifact<'a>),
    InputSuffix {
        artifact: Artifact<'a>,
        suffix: &'a str,
    },
    Output,
    OutputDir,
}

#[derive(Tyle)]
pub(super) struct PathEnv<'a> {
    pub(super) key: &'a str,
    pub(super) artifacts: Vec<Artifact<'a>>,
    pub(super) suffix: &'a str,
    pub(super) separator: &'a str,
}

#[derive(Tyle)]
pub(super) struct Inputs<'a> {
    #[tyle(default = [])]
    pub(super) sources: Vec<String>,
    #[tyle(default = [])]
    pub(super) deps: Vec<Artifact<'a>>,
    #[tyle(default = [])]
    pub(super) env: Vec<EnvVar<'a>>,
    #[tyle(default = [])]
    pub(super) paths: Vec<PathEnv<'a>>,
}

#[derive(Tyle)]
pub(super) struct GenOptions<'a> {
    pub(super) inputs: Inputs<'a>,
    #[tyle(default = [])]
    pub(super) publish: Vec<String>,
    #[tyle(default = false)]
    pub(super) package: bool,
}

#[derive(Tyle)]
pub(super) struct CargoOptions<'a> {
    pub(super) inputs: Inputs<'a>,
    #[tyle(default = false)]
    pub(super) locked: bool,
    pub(super) builder: CargoBuilder<'a>,
    #[tyle(default = None)]
    pub(super) freshness: Option<CargoFreshness>,
}

pub(super) struct LoweredInputs {
    pub(super) sources: Vec<String>,
    pub(super) deps: Vec<String>,
    pub(super) args: Vec<String>,
    pub(super) env: BTreeMap<String, String>,
}

impl Inputs<'_> {
    pub(super) fn lower(
        self,
        name: &str,
        args: Vec<Arg<'_>>,
        output: bool,
    ) -> Result<LoweredInputs> {
        let mut deps: Vec<_> = self
            .deps
            .into_iter()
            .map(|artifact| artifact.label().into_owned())
            .collect();
        fn reference(deps: &mut Vec<String>, artifact: Artifact<'_>) -> String {
            let index = deps.len();
            deps.push(artifact.label().into_owned());
            format!("{{dep:{index}}}")
        }
        let args = args
            .into_iter()
            .map(|arg| match arg {
                Arg::Literal(text) => {
                    ensure!(
                        !["{dep:", "{depdir:", "{out}", "{dir}"]
                            .iter()
                            .any(|pattern| text.contains(pattern)),
                        "use typed arguments for output and artifact references in {name}"
                    );
                    Ok(text.to_owned())
                }
                Arg::Input(artifact) => Ok(reference(&mut deps, artifact)),
                Arg::InputSuffix { artifact, suffix } => {
                    let existing = deps.iter().position(|label| artifact.matches(label));
                    let reference = existing.map_or_else(
                        || reference(&mut deps, artifact),
                        |i| format!("{{dep:{i}}}"),
                    );
                    Ok(reference + suffix)
                }
                Arg::Output if output => Ok("{out}".to_owned()),
                Arg::OutputDir if output => Ok("{dir}".to_owned()),
                Arg::Output | Arg::OutputDir => bail!("{name} does not declare an output"),
            })
            .collect::<Result<_>>()?;
        let mut env = environment(name, self.env)?;
        for paths in self.paths {
            let parts = paths
                .artifacts
                .into_iter()
                .map(|artifact| {
                    let index = deps
                        .iter()
                        .position(|label| artifact.matches(label))
                        .with_context(|| {
                            format!(
                                "{} references undeclared artifact {} in {name}",
                                paths.key,
                                artifact.label()
                            )
                        })?;
                    Ok(format!("{{depdir:{index}}}{}", paths.suffix))
                })
                .collect::<Result<Vec<_>>>()?;
            insert_env(name, &mut env, paths.key, parts.join(paths.separator))?;
        }
        Ok(LoweredInputs {
            sources: self.sources,
            deps,
            args,
            env,
        })
    }
}
