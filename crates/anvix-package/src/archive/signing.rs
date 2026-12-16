use super::*;

pub const FILE: &str = "anvix:sign";
pub const BUNDLE: &str = "anvix:sign-bundle";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    signer: Signer,
    bundle: Option<String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Signer {
    Gpg {
        fingerprint: String,
        #[serde(default)]
        armor: bool,
    },
    Codesign {
        identity: String,
        #[serde(default)]
        hardened_runtime: bool,
        timestamp: Option<bool>,
    },
    Signtool {
        thumbprint: String,
        timestamp_url: Option<String>,
    },
}

fn parse(args: &[String]) -> Result<Request> {
    let [json] = args else {
        bail!("expected signing configuration")
    };
    serde_json::from_str(json).context("invalid signing configuration")
}

pub fn tool(args: &[String]) -> Result<&'static str> {
    Ok(match parse(args)?.signer {
        Signer::Gpg { .. } => "gpg",
        Signer::Codesign { .. } => "codesign",
        Signer::Signtool { .. } => "signtool",
    })
}

pub fn validate(tool: &str, args: &[String], out: &str, srcs: &[String]) -> Result<()> {
    let Request { signer, bundle } = parse(args)?;
    ensure!(
        (tool == BUNDLE) == bundle.is_some(),
        "invalid signing output"
    );
    ensure!(
        srcs.len() == 1 || (srcs.len() == 2 && matches!(signer, Signer::Codesign { .. })),
        "expected one signing input and optional codesign entitlements"
    );
    if let Some(product) = bundle {
        leaf(&product)?;
        ensure!(
            matches!(signer, Signer::Codesign { .. })
                && out == "bundle/.ready"
                && srcs[0].starts_with("//"),
            "a Mac bundle requires codesign and a generated input"
        );
    } else {
        leaf(out)?;
    }
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    match signer {
        Signer::Gpg { fingerprint, armor } => {
            ensure!(
                matches!(fingerprint.len(), 40 | 64) && hex(&fingerprint),
                "expected a full GPG key fingerprint"
            );
            ensure!(
                out.ends_with(if armor { ".asc" } else { ".sig" }),
                "expected .asc for armored or .sig for binary signatures"
            );
        }
        Signer::Codesign { identity, .. } => ensure!(
            !identity.trim().is_empty() && !identity.chars().any(char::is_control),
            "invalid codesign identity"
        ),
        Signer::Signtool {
            thumbprint,
            timestamp_url,
        } => {
            ensure!(
                thumbprint.len() == 40 && hex(&thumbprint),
                "expected a certificate SHA-1 thumbprint"
            );
            if let Some(url) = timestamp_url {
                ensure!(
                    url.starts_with("https://")
                        && !url.contains('@')
                        && !url.chars().any(char::is_whitespace),
                    "expected a public HTTPS timestamp URL"
                );
            }
        }
    }
    Ok(())
}

// Never mutate the input artifact or restore a signing decision from cache.
pub fn build(
    run: Run,
    args: &[String],
    sources: &[String],
    pkg: &Path,
    exe: &Path,
    out: &str,
) -> Result<PathBuf> {
    let Request { signer, bundle } = parse(args)?;
    let base = Path::new(".anvix/signed/v1");
    fs::create_dir_all(base)?;
    let tmp = tempfile::tempdir_in(base.canonicalize()?)?;
    let dest = tmp.path().join(out);
    let source = pkg.join(&sources[0]);
    ensure!(
        source.symlink_metadata()?.is_file(),
        "expected a regular signing input"
    );
    let source = source.canonicalize()?;
    let target = if let Some(product) = &bundle {
        let name = format!("{product}.app");
        let root = source.parent().unwrap().join(&name);
        ensure!(
            root.symlink_metadata()?.is_dir(),
            "expected a Mac application directory"
        );
        let mut files = Files::new();
        tree(&mut files, &root, None, "")?;
        let app = dest.parent().unwrap().join(name);
        stage(&files, &app)?;
        app
    } else {
        if !matches!(signer, Signer::Gpg { .. }) {
            fs::copy(&source, &dest)?;
        }
        dest.clone()
    };
    match signer {
        Signer::Gpg { fingerprint, armor } => {
            let mut cmd = Command::new(exe);
            cmd.args([
                "--batch",
                "--no-tty",
                "--local-user",
                &fingerprint,
                "--detach-sign",
            ]);
            if armor {
                cmd.arg("--armor");
            }
            run(cmd.arg("--output").arg(&dest).arg(&source))?;
            run(Command::new(exe)
                .args(["--batch", "--verify"])
                .arg(&dest)
                .arg(&source))?;
        }
        Signer::Codesign {
            identity,
            hardened_runtime,
            timestamp,
        } => {
            let mut cmd = Command::new(exe);
            cmd.args(["--force", "--sign", &identity]);
            if hardened_runtime {
                cmd.args(["--options", "runtime"]);
            }
            if let Some(value) = timestamp {
                cmd.arg(if value {
                    "--timestamp"
                } else {
                    "--timestamp=none"
                });
            }
            // Relocation invalidates vendor signatures. Sign nested code before
            // sealing the outer bundle; entitlements apply only to the app.
            if bundle.is_some() {
                for folder in ["Contents/Frameworks", "Contents/PlugIns"] {
                    let dir = target.join(folder);
                    if !dir.is_dir() {
                        continue;
                    }
                    let mut nested = Files::new();
                    tree(&mut nested, &dir, None, "")?;
                    for path in nested.values() {
                        if !matches!(
                            goblin::Object::parse(&fs::read(path)?),
                            Ok(goblin::Object::Mach(_))
                        ) {
                            continue;
                        }
                        run(Command::new(exe).args(cmd.get_args()).arg(path))?;
                    }
                }
            }
            if let Some(path) = sources.get(1) {
                cmd.arg("--entitlements")
                    .arg(pkg.join(path).canonicalize()?);
            }
            run(cmd.arg(&target))?;
            run(Command::new(exe)
                .args(["--verify", "--strict"])
                .arg(&target))?;
        }
        Signer::Signtool {
            thumbprint,
            timestamp_url,
        } => {
            let mut cmd = Command::new(exe);
            cmd.args(["sign", "/fd", "SHA256", "/sha1", &thumbprint]);
            if let Some(url) = timestamp_url {
                cmd.args(["/tr", &url, "/td", "SHA256"]);
            }
            run(cmd.arg(&target))?;
            run(Command::new(exe).args(["verify", "/pa"]).arg(&target))?;
        }
    }
    if bundle.is_some() {
        File::create_new(&dest)?;
    } else {
        ensure!(
            dest.symlink_metadata()?.is_file() && dest.metadata()?.len() > 0,
            "missing signed output"
        );
        checksum(&dest)?;
    }
    let _ = tmp.keep();
    Ok(dest)
}
