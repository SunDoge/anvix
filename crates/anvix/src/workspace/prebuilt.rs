//! Immutable downloads and merged SDK trees are separate cached actions.
use super::{archive::Links, *};

const DOWNLOAD: &str = "anvix:download";
const SDK_FILE: &str = "anvix:sdk-file";
const SDK: &str = "anvix:sdk";
pub fn handles(tool: &str) -> bool {
    matches!(tool, DOWNLOAD | SDK | SDK_FILE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Spec {
    version: String,
    triple: String,
    layers: Vec<Layer>,
    strip_prefix: Option<String>,
    relocate_prefix: Option<String>,
    pkg_config_dirs: Vec<String>,
}

#[derive(Deserialize)]
struct Layer {
    format: String,
    extract: Option<Extract>,
}

#[derive(Deserialize)]
struct Extract {
    tool: String,
    args: Vec<String>,
    #[serde(default)]
    roots: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(args: &[String]) -> Result<T> {
    let [raw] = args else {
        bail!("expected one prebuilt specification")
    };
    Ok(serde_json::from_str(raw)?)
}

pub fn validate(tool: &str, args: &[String], out: &str, count: usize) -> Result<()> {
    if tool == SDK_FILE {
        ensure!(
            args.len() == 1 && count == 1,
            "expected one SDK and one relative path"
        );
        return archive::check(Path::new(&args[0]));
    }
    if tool == DOWNLOAD {
        let spec: archive::Archive = parse(args)?;
        ensure!(
            count == 0 && spec.executable.is_empty(),
            "invalid file download"
        );
        return spec.validate_download();
    }
    let spec: Spec = parse(args)?;
    ensure!(
        out == "sdk/.anvix-sdk"
            && count > 0
            && count == spec.layers.len()
            && !spec.version.is_empty()
            && !spec.triple.is_empty(),
        "invalid SDK inputs"
    );
    for p in spec.strip_prefix.iter().chain(&spec.pkg_config_dirs) {
        archive::check(Path::new(p))?;
    }
    if let Some(prefix) = spec.relocate_prefix {
        ensure!(
            !prefix.is_empty() && !prefix.contains(['\n', '\r']),
            "invalid relocation prefix"
        );
    }
    for l in spec.layers {
        if let Some(x) = &l.extract {
            for root in &x.roots {
                archive::check(Path::new(root))?;
            }
        }
        match (l.format.as_str(), l.extract) {
            ("tar" | "tar.gz" | "tar.xz" | "tar.zst" | "deb" | "zip", None) => (),
            ("exe" | "pkg" | "msi" | "custom", Some(x)) => ensure!(
                !x.tool.is_empty()
                    && ["{archive}", "{dir}"]
                        .iter()
                        .all(|v| x.args.iter().any(|arg| arg.contains(v))),
                "extract command requires {{archive}} and {{dir}}"
            ),
            _ => bail!("invalid extraction policy for {}", l.format),
        }
    }
    Ok(())
}

fn executable(pkg: &Path, tool: &str) -> Result<PathBuf> {
    if platform::is_tool_path(tool) {
        platform::find_tool(std::path::absolute(pkg.join(tool))?)
    } else {
        find(tool)
    }
}

pub fn fingerprint(tool: &str, args: &[String], pkg: &Path) -> Result<String> {
    let mut tools = vec![];
    if tool == SDK {
        for layer in parse::<Spec>(args)?.layers {
            if let Some(x) = layer.extract {
                tools.push(hash(&executable(pkg, &x.tool)?)?);
            }
        }
    }
    key("prebuilt-v1", (tool, tools))
}

// Copy only regular files from user extractors. Resolve links after all layers
// are combined so a development package can reference its runtime counterpart.
fn merge(base: &Path, rel: &Path, root: &Path, links: &mut Links) -> Result<()> {
    for entry in fs::read_dir(base.join(rel))? {
        let entry = entry?;
        let path = rel.join(entry.file_name());
        archive::check(&path)?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            merge(base, &path, root, links)?;
        } else if ty.is_symlink() {
            archive::record_link(links, &path, &fs::read_link(entry.path())?, true)?;
        } else {
            let dest = root.join(path);
            ensure!(
                ty.is_file() && !dest.exists(),
                "invalid or duplicate SDK file {}",
                dest.display()
            );
            fs::create_dir_all(dest.parent().context("missing SDK file directory")?)?;
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn relocate(root: &Path, dirs: &[String], prefix: &str) -> Result<()> {
    for dir in dirs {
        let up = "/..".repeat(dir.split('/').count());
        let new = format!("${{pcfiledir}}{up}");
        for entry in fs::read_dir(root.join(dir))? {
            let path = entry?.path();
            if path.extension().is_some_and(|x| x == "pc") {
                let text = fs::read_to_string(&path)?;
                let mut result = String::new();
                for line in text.lines() {
                    if let Some((name, value)) = line.split_once('=')
                        && !name.contains([' ', ':'])
                        && let Some(rest) = value.strip_prefix(prefix)
                        && (rest.is_empty() || rest.starts_with('/'))
                    {
                        result.push_str(&format!("{name}={new}{rest}\n"));
                    } else {
                        result.push_str(line);
                        result.push('\n');
                    }
                }
                fs::write(path, result)?;
            }
        }
    }
    Ok(())
}

impl Extract {
    fn unpack(
        &self,
        pkg: &Path,
        path: &Path,
        dir: &Path,
        root: &Path,
        links: &mut Links,
    ) -> Result<()> {
        let archive = platform::canonicalize(path)?;
        let mut cmd = Command::new(executable(pkg, &self.tool)?);
        cmd.current_dir(pkg);
        for arg in &self.args {
            let mut value = arg.clone();
            platform::replace_command_path(&mut value, "{archive}", &archive);
            platform::replace_command_path(&mut value, "{dir}", dir);
            cmd.arg(value);
        }
        run(&mut cmd)?;
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "expected extractor output directory"
        );
        if self.roots.is_empty() {
            merge(dir, Path::new(""), root, links)?;
        } else {
            let base = dir.canonicalize()?;
            for path in &self.roots {
                let selected = base
                    .join(path)
                    .canonicalize()
                    .with_context(|| format!("missing extractor root {path}"))?;
                ensure!(selected.starts_with(&base), "extractor root escapes output");
                merge(&selected, Path::new(""), root, links)?;
            }
        }
        Ok(())
    }
}

pub fn build(tool: &str, args: &[String], deps: &[PathBuf], pkg: &Path, dest: &Path) -> Result<()> {
    let parent = dest.parent().context("missing prebuilt output directory")?;
    if tool == SDK_FILE {
        let ([marker], [relative]) = (deps, args) else {
            bail!("expected one SDK and one relative path")
        };
        ensure!(
            marker.file_name().is_some_and(|n| n == ".anvix-sdk"),
            "expected a prebuilt SDK"
        );
        let base = marker
            .parent()
            .context("missing SDK root")?
            .canonicalize()?;
        let file = base
            .join(relative)
            .canonicalize()
            .with_context(|| format!("missing SDK file {relative}"))?;
        ensure!(
            file.starts_with(&base) && file.is_file(),
            "invalid SDK file"
        );
        fs::copy(file, dest)?;
        return Ok(());
    }
    if tool == DOWNLOAD {
        let file = parse::<archive::Archive>(args)?.download()?;
        fs::create_dir_all(parent)?;
        fs::copy(file, dest)?;
        return Ok(());
    }
    let spec: Spec = parse(args)?;
    let sdk = parent;
    let temp = tempfile::tempdir_in(sdk.parent().context("missing SDK staging directory")?)?;
    let root = temp.path().join("merged");
    fs::create_dir(&root)?;
    let mut links = Links::new();
    for (i, (layer, path)) in spec.layers.iter().zip(deps).enumerate() {
        if let Some(extract) = &layer.extract {
            let dir = temp.path().join(format!("layer-{i}"));
            extract.unpack(pkg, path, &dir, &root, &mut links)?;
            fs::remove_dir_all(dir)?;
        } else {
            let input = fs::File::open(path)?;
            archive::unpack(&layer.format, input, &root, &mut links)?;
        }
    }
    archive::resolve_links(&root, &links)?;
    let prefix = Path::new(spec.strip_prefix.as_deref().unwrap_or(""));
    fs::rename(root.join(prefix), sdk).context("missing SDK stripPrefix")?;
    if let Some(p) = spec.relocate_prefix {
        relocate(sdk, &spec.pkg_config_dirs, &p)?;
    }
    let aliases = links
        .iter()
        .filter_map(|(from, to)| {
            Some((
                from.strip_prefix(prefix).ok()?,
                to.strip_prefix(prefix).ok()?,
            ))
        })
        .collect::<BTreeMap<_, _>>();
    ensure!(!dest.exists(), "SDK marker collision");
    fs::write(dest, serde_json::to_vec(&aliases)?)?;
    Ok(())
}
