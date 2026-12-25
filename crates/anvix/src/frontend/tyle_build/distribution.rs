//! Typed requests for the existing packaging, signing and SDK actions.
use super::*;
use serde_json::json;

#[derive(Tyle, Serialize)]
pub(super) struct MacApp {
    product: String,
    version: String,
    identifier: String,
    executable: String,
}

#[derive(Tyle, Serialize)]
pub(super) struct Msi {
    product: String,
    version: String,
    manufacturer: String,
    #[serde(rename = "upgradeCode")]
    upgrade_code: String,
}

#[derive(Tyle)]
pub(super) enum DesktopPackage {
    Msi(Msi),
    MacZip(MacApp),
    MacBundle(MacApp),
    Dmg(MacApp),
    BundleDmg(String),
}

#[derive(Tyle)]
pub(super) struct CodeSign {
    identity: String,
    #[tyle(default = false)]
    hardened_runtime: bool,
    #[tyle(default = None)]
    timestamp: Option<bool>,
    #[tyle(default = None)]
    entitlements: Option<String>,
}

#[derive(Tyle)]
pub(super) enum Signer {
    Gpg {
        fingerprint: String,
        armor: bool,
    },
    Codesign(CodeSign),
    Signtool {
        thumbprint: String,
        timestamp_url: Option<String>,
    },
}

#[derive(Tyle, Serialize)]
struct Extract {
    tool: String,
    args: Vec<String>,
    #[tyle(default = [])]
    roots: Vec<String>,
    #[tyle(default = [])]
    srcs: Vec<String>,
}

#[derive(Tyle)]
enum LayerFormat {
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarZst,
    Deb,
    Pkg(Extract),
    Msi(Extract),
    Exe(Extract),
    Custom(Extract),
}

impl LayerFormat {
    fn parts(self) -> (&'static str, Option<Extract>) {
        match self {
            Self::Zip => ("zip", None),
            Self::Tar => ("tar", None),
            Self::TarGz => ("tar.gz", None),
            Self::TarXz => ("tar.xz", None),
            Self::TarZst => ("tar.zst", None),
            Self::Deb => ("deb", None),
            Self::Pkg(x) => ("pkg", Some(x)),
            Self::Msi(x) => ("msi", Some(x)),
            Self::Exe(x) => ("exe", Some(x)),
            Self::Custom(x) => ("custom", Some(x)),
        }
    }
}

#[derive(Tyle)]
struct SdkLayer<'a> {
    archive: Artifact<'a>,
    format: LayerFormat,
}

#[derive(Tyle)]
pub(super) struct SdkOptions<'a> {
    version: String,
    layers: Vec<SdkLayer<'a>>,
    #[tyle(default = None)]
    strip_prefix: Option<String>,
    #[tyle(default = None)]
    relocate_prefix: Option<String>,
    #[tyle(default = [])]
    pkg_config_dirs: Vec<String>,
}

#[derive(Tyle)]
pub(super) enum Distribution<'a> {
    Nsis {
        name: &'a str,
        out: &'a str,
        script: &'a str,
        defines: Vec<EnvVar<'a>>,
        files: Vec<ArchiveFile<'a>>,
        tree: Option<&'a str>,
        tree_prefix: Option<&'a str>,
    },
    Desktop {
        name: &'a str,
        out: &'a str,
        kind: DesktopPackage,
        files: Vec<ArchiveFile<'a>>,
        tree: Option<&'a str>,
        tree_prefix: Option<&'a str>,
    },
    Sign {
        name: &'a str,
        out: &'a str,
        source: &'a str,
        signer: Signer,
        bundle: Option<String>,
    },
    Sdk {
        name: &'a str,
        options: SdkOptions<'a>,
    },
    SdkFile {
        name: &'a str,
        sdk: Artifact<'a>,
        path: &'a str,
    },
}

pub(super) fn sdk() -> String {
    declarations!(
        MacApp,
        Msi,
        DesktopPackage,
        CodeSign,
        Signer,
        Extract,
        LayerFormat,
        SdkLayer,
        SdkOptions,
        Distribution
    )
}

pub(super) fn builtin(tool: &'static str, out: &str, args: Vec<String>) -> Kind {
    Kind::Genrule {
        tool: tool.into(),
        out: out.into(),
        args: args.into(),
        publish: vec![],
        package: false,
        env: Default::default(),
    }
}

impl<'a> Distribution<'a> {
    pub(super) fn lower(self, ctx: &BuildContext) -> Result<RuleParts<'a>> {
        Ok(match self {
            Self::Nsis {
                name,
                out,
                script,
                defines,
                files,
                tree,
                tree_prefix,
            } => {
                let mut parts = Package {
                    name,
                    out,
                    files,
                    tree,
                    tree_prefix,
                    format: "nsis",
                    metadata: Metadata::Nsis {
                        defines: environment(name, defines)?,
                    },
                }
                .lower(&ctx.target_arch)?;
                parts.1.push(script.to_owned());
                parts
            }
            Self::Desktop {
                name,
                out,
                kind,
                files,
                tree,
                tree_prefix,
            } => {
                let (format, metadata) = match kind {
                    DesktopPackage::Msi(msi) => ("msi", Metadata::Msi(msi)),
                    DesktopPackage::MacZip(app) => ("zip", Metadata::Mac { app }),
                    DesktopPackage::MacBundle(app) => ("bundle", Metadata::Mac { app }),
                    DesktopPackage::Dmg(app) => ("dmg", Metadata::Mac { app }),
                    DesktopPackage::BundleDmg(product) => {
                        ensure!(
                            tree.is_some() && files.is_empty() && tree_prefix.is_none(),
                            "expected a single Mac bundle"
                        );
                        ("dmg", Metadata::Bundle { product })
                    }
                };
                Package {
                    name,
                    out,
                    files,
                    tree,
                    tree_prefix,
                    format,
                    metadata,
                }
                .lower(&ctx.target_arch)?
            }
            Self::Sign {
                name,
                out,
                source,
                signer,
                bundle,
            } => {
                let mut srcs = vec![source.to_owned()];
                let signer = match signer {
                    Signer::Gpg { fingerprint, armor } => {
                        json!({"kind":"gpg","fingerprint":fingerprint,"armor":armor})
                    }
                    Signer::Codesign(code) => {
                        srcs.extend(code.entitlements);
                        json!({"kind":"codesign","identity":code.identity,"hardenedRuntime":code.hardened_runtime,"timestamp":code.timestamp})
                    }
                    Signer::Signtool {
                        thumbprint,
                        timestamp_url,
                    } => {
                        json!({"kind":"signtool","thumbprint":thumbprint,"timestampUrl":timestamp_url})
                    }
                };
                let tool = if bundle.is_some() {
                    signing::BUNDLE
                } else {
                    signing::FILE
                };
                let spec = json!({"signer":signer,"bundle":bundle});
                (
                    name,
                    srcs,
                    vec![],
                    builtin(tool, out, vec![spec.to_string()]),
                )
            }
            Self::Sdk { name, options } => {
                let mut deps = vec![];
                let mut srcs = vec![];
                let mut layers = vec![];
                for layer in options.layers {
                    deps.push(layer.archive.label().into_owned());
                    let (format, extract) = layer.format.parts();
                    if let Some(extract) = &extract {
                        srcs.extend(extract.srcs.iter().cloned());
                    }
                    layers.push(json!({"format":format,"extract":extract}));
                }
                let spec = json!({"version":options.version,"triple":ctx.target,"layers":layers,
                    "stripPrefix":options.strip_prefix,"relocatePrefix":options.relocate_prefix,"pkgConfigDirs":options.pkg_config_dirs});
                (
                    name,
                    srcs,
                    deps,
                    builtin("anvix:sdk", "sdk/.anvix-sdk", vec![spec.to_string()]),
                )
            }
            Self::SdkFile { name, sdk, path } => {
                let out = path.rsplit('/').next().context("missing SDK filename")?;
                (
                    name,
                    vec![],
                    vec![sdk.label().into_owned()],
                    builtin("anvix:sdk-file", out, vec![path.to_owned()]),
                )
            }
        })
    }
}
