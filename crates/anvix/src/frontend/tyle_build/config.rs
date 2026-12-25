//! Workspace providers produce the same declarations as WORKSPACE.ts.
use super::*;
use serde_json::json;
use workspace::{Declaration, Provider};

#[derive(Tyle)]
enum GitRevision {
    Branch(String),
    Tag(String),
    Commit(String),
}

#[derive(Tyle)]
struct GitSource {
    url: String,
    revision: GitRevision,
    #[tyle(default = None)]
    push_url: Option<String>,
    #[tyle(default = [])]
    sparse: Vec<String>,
    #[tyle(default = false)]
    recursive_submodules: bool,
    #[tyle(default = false)]
    copy_symlinks: bool,
    #[tyle(default = false)]
    lfs: bool,
}

#[derive(Tyle)]
pub(super) enum Checksum {
    Sha256(String),
    Blake3(String),
    Integrity(String),
}

#[derive(Tyle)]
pub(super) struct Download {
    urls: Vec<String>,
    checksum: Checksum,
}

impl Download {
    pub(super) fn spec(self, format: Option<String>) -> serde_json::Value {
        let mut spec = json!({"urls": self.urls, "format": format});
        let (key, value) = match self.checksum {
            Checksum::Sha256(s) => ("sha256", s),
            Checksum::Blake3(s) => ("blake3", s),
            Checksum::Integrity(s) => ("integrity", s),
        };
        spec[key] = value.into();
        spec
    }
}

#[derive(Tyle)]
enum Repository {
    Git(GitSource),
    Http {
        download: Download,
        format: Option<String>,
        strip_prefix: Option<String>,
    },
}

impl Repository {
    fn spec(self) -> serde_json::Value {
        match self {
            Self::Git(git) => {
                let mut spec = json!({"kind":"git","url":git.url,"pushUrl":git.push_url,
                    "sparse":git.sparse,"lfs":git.lfs,
                    "submodules":git.recursive_submodules.then_some("recursive"),
                    "symlinks":git.copy_symlinks.then_some("copy")});
                let (key, value) = match git.revision {
                    GitRevision::Branch(s) => ("branch", s),
                    GitRevision::Tag(s) => ("tag", s),
                    GitRevision::Commit(s) => ("commit", s),
                };
                spec[key] = value.into();
                spec
            }
            Self::Http {
                download,
                format,
                strip_prefix,
            } => json!({"kind":"http",
                "archive":download.spec(format), "stripPrefix":strip_prefix}),
        }
    }
}

#[derive(Tyle)]
enum RustProfile {
    Minimal,
    Default,
    Complete,
}

#[derive(Tyle)]
struct Rustup {
    #[tyle(default = None)]
    profile: Option<RustProfile>,
    #[tyle(default = [])]
    components: Vec<String>,
    #[tyle(default = [])]
    targets: Vec<String>,
}

#[derive(Tyle)]
enum ToolProvider {
    Mise,
    MisePackage(String),
    System,
    SystemPath(String),
    Archive {
        download: Download,
        executable: String,
        format: Option<String>,
    },
    RulesPython,
    BazelYq,
}

impl ToolProvider {
    fn lower(self) -> Result<Provider> {
        Ok(match self {
            Self::Mise => Provider::Mise { package: None },
            Self::MisePackage(package) => Provider::Mise {
                package: Some(package),
            },
            Self::System => Provider::System { path: None },
            Self::SystemPath(path) => Provider::System {
                path: Some(path.into()),
            },
            Self::Archive {
                download,
                executable,
                format,
            } => {
                let mut spec = download.spec(format);
                spec["executable"] = executable.into();
                Provider::Archive(serde_json::from_value(spec)?)
            }
            Self::RulesPython => Provider::Bazel {
                rule: workspace::BazelRule::Python,
            },
            Self::BazelYq => Provider::Bazel {
                rule: workspace::BazelRule::Yq,
            },
        })
    }
}

#[derive(Tyle)]
struct NpmDependency {
    name: String,
    version: String,
    #[tyle(default = "https://registry.npmjs.org/")]
    registry: String,
    #[tyle(default = [])]
    opaque_types: Vec<String>,
}

#[derive(Tyle)]
struct Workspace {
    name: String,
    #[tyle(default = [])]
    members: Vec<String>,
    #[tyle(default = [])]
    dependencies: Vec<NpmDependency>,
}

#[derive(Tyle)]
struct External {
    name: String,
    source: Repository,
    #[tyle(default = [])]
    patches: Vec<String>,
    #[tyle(default = false)]
    build_file: bool,
}

#[derive(Tyle)]
enum WorkspaceRule {
    Project(Workspace),
    Toolchain {
        name: String,
        version: String,
        provider: ToolProvider,
    },
    Rust {
        version: String,
        provider: Rustup,
    },
    External(External),
    RemoteCache {
        url: String,
        level: i64,
    },
}

impl NpmDependency {
    fn lower(self) -> Result<workspace::npm::Dependency> {
        Ok(serde_json::from_value(json!({
            "kind": "npm",
            "name": self.name,
            "version": self.version,
            "registry": self.registry,
            "opaqueTypes": self.opaque_types,
        }))?)
    }
}

impl WorkspaceRule {
    fn lower(self) -> Result<Declaration> {
        Ok(match self {
            Self::Project(w) => Declaration::Workspace {
                name: w.name,
                members: w.members,
                dependencies: w
                    .dependencies
                    .into_iter()
                    .map(NpmDependency::lower)
                    .collect::<Result<_>>()?,
            },
            Self::Toolchain {
                name,
                version,
                provider,
            } => Declaration::Toolchain {
                name,
                version,
                provider: provider.lower()?,
            },
            Self::Rust { version, provider } => Declaration::Toolchain {
                name: "rust".into(),
                version,
                provider: Provider::Rustup {
                    profile: match provider.profile.unwrap_or(RustProfile::Minimal) {
                        RustProfile::Minimal => workspace::Profile::Minimal,
                        RustProfile::Default => workspace::Profile::Default,
                        RustProfile::Complete => workspace::Profile::Complete,
                    },
                    components: provider.components,
                    targets: provider.targets,
                },
            },
            Self::External(e) => Declaration::External(serde_json::from_value(json!({
                "name": e.name, "source": e.source.spec(), "patches": e.patches, "buildFile": e.build_file,
            }))?),
            Self::RemoteCache { url, level } => Declaration::Cache {
                remote: cache::Settings {
                    url,
                    level: level.try_into().context("invalid zstd compression level")?,
                },
            },
        })
    }
}

pub(super) fn sdk() -> String {
    declarations!(
        GitRevision,
        GitSource,
        Checksum,
        Download,
        Repository,
        RustProfile,
        Rustup,
        ToolProvider,
        NpmDependency,
        Workspace,
        External,
        WorkspaceRule
    )
}

fn entry(module: &Module) -> Result<tyle::Callback<(), Vec<WorkspaceRule>>> {
    module
        .function("workspace")
        .context("expected pub fn workspace() -> Vec<core::WorkspaceRule>")
}

pub(super) fn check(path: &Path) -> Result<()> {
    entry(&compile(path)?.0)?;
    Ok(())
}

pub(crate) fn load(path: &Path) -> Result<Vec<Declaration>> {
    let _span = trace::span("tyle", "WORKSPACE.tyl");
    let (module, _) = compile(path)?;
    let workspace = entry(&module)?;
    with_vm(&module, path, |vm| {
        workspace.map_array_with_budget(vm, (), 16_000_000, 32 << 20, WorkspaceRule::lower)
    })
}
