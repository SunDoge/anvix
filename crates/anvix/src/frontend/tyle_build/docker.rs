//! BuildKit owns the local image store. Always use ToolBuild for Docker.
use super::*;

#[derive(Tyle)]
enum DockerInput<'a> {
    Local(String),
    Generated(Artifact<'a>),
}

#[derive(Tyle)]
struct DockerContext<'a> {
    name: String,
    source: DockerInput<'a>,
}

#[derive(Tyle)]
pub(super) struct DockerOptions<'a> {
    tag: String,
    #[tyle(default = ".")]
    context: String,
    #[tyle(default = None)]
    dockerfile: Option<DockerInput<'a>>,
    #[tyle(default = [])]
    contexts: Vec<DockerContext<'a>>,
    #[tyle(default = None)]
    builder: Option<String>,
    #[tyle(default = None)]
    target: Option<String>,
    #[tyle(default = None)]
    platform: Option<String>,
    #[tyle(default = false)]
    pull: bool,
    #[tyle(default = false)]
    no_cache: bool,
    #[tyle(default = [])]
    build_args: Vec<EnvVar<'a>>,
    #[tyle(default = [])]
    labels: Vec<EnvVar<'a>>,
}

#[derive(Tyle)]
pub(super) enum DockerFormat {
    Docker,
    Oci,
}

pub(super) fn sdk(public: bool) -> String {
    declarations!(public; DockerInput,DockerContext,DockerOptions,DockerFormat)
}

fn local(path: String) -> Result<String> {
    ensure!(
        !path.is_empty()
            && path != "-"
            && !path.starts_with(['/', '\\'])
            && !path.contains([':', '\0', '\r', '\n'])
            && !path.split(['/', '\\']).any(|p| p == ".."),
        "expected a package-relative Docker path"
    );
    Ok(if path.starts_with('-') {
        format!("./{path}")
    } else {
        path
    })
}

impl DockerOptions<'_> {
    pub(super) fn lower<'a>(
        mut self,
        name: &'a str,
        archive: Option<(DockerFormat, &str)>,
        inputs: Inputs<'_>,
        attrs: &mut providers::Attributes,
    ) -> Result<RuleParts<'a>> {
        ensure!(
            !self.tag.is_empty() && !self.tag.starts_with('-'),
            "invalid Docker tag"
        );
        let mut args = vec!["buildx".into(), "build".into()];
        let out = if let Some((format, out)) = archive {
            ensure!(!out.contains([',', '"']), "invalid Docker export filename");
            let format = match format {
                DockerFormat::Docker => "docker",
                DockerFormat::Oci => "oci",
            };
            args.extend(["--output".into(), format!("type={format},dest={{out}}")]);
            Some(out.into())
        } else {
            args.push("--load".into());
            None
        };
        args.extend(["--tag".into(), self.tag]);
        for (key, val) in [
            ("--builder", self.builder),
            ("--target", self.target),
            ("--platform", self.platform),
        ] {
            if let Some(val) = val {
                args.extend([key.into(), val]);
            }
        }
        let mut inputs = inputs.lower(name, vec![], false, attrs)?;
        // Match command(): explicit context dependencies precede argument references.
        let file_index = args.len() + 1;
        let mut generated = None;
        if let Some(file) = self.dockerfile {
            args.push("--file".into());
            match file {
                DockerInput::Local(path) => args.push(local(path)?),
                DockerInput::Generated(a) => {
                    generated = Some(a);
                    args.push(String::new());
                }
            }
        }
        if self.pull {
            args.push("--pull".into());
        }
        if self.no_cache {
            args.push("--no-cache".into());
        }
        for (flag, vars) in [("--build-arg", self.build_args), ("--label", self.labels)] {
            for (k, v) in environment(name, vars)? {
                args.extend([flag.into(), format!("{k}={v}")]);
            }
        }
        self.contexts.sort_by(|a, b| a.name.cmp(&b.name));
        ensure!(
            !self.contexts.windows(2).any(|w| w[0].name == w[1].name),
            "duplicate Docker context"
        );
        for context in self.contexts {
            let key = context.name;
            ensure!(
                key.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && key.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b"_.-".contains(&b)),
                "invalid Docker context name"
            );
            let path = match context.source {
                DockerInput::Local(path) => local(path)?,
                DockerInput::Generated(a) => {
                    let i = inputs.deps.len();
                    inputs.deps.push(a.label().into_owned());
                    format!("{{depdir:{i}}}")
                }
            };
            args.extend(["--build-context".into(), format!("{key}={path}")]);
        }
        if let Some(file) = generated {
            args[file_index] = format!("{{dep:{}}}", inputs.deps.len());
            inputs.deps.push(file.label().into_owned());
        }
        args.push(local(self.context)?);
        Ok((
            name,
            inputs.sources,
            inputs.deps,
            Kind::ToolBuild {
                tool: "docker".into(),
                args: Arc::new(args),
                package: out.is_some(),
                out,
                env: inputs.env,
                launcher: vec![],
                executable: false,
            },
        ))
    }
}
