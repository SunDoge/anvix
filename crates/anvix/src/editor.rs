//! Editor projects are independent of the virtual filesystem used to build.
//! Isolate package globals and never replace a hand-written editor config.
use super::*;
use serde_json::{Value, json};
use std::io::Write;

fn write(path: &Path, text: &str) -> Result<()> {
    if fs::read(path).is_ok_and(|bytes| bytes == text.as_bytes()) {
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(text.as_bytes())?;
    if path.try_exists()? {
        tmp.persist(path)?;
    } else {
        tmp.persist_noclobber(path)?;
    }
    println!("Generated {}", path.display());
    Ok(())
}

fn projects(dir: &Path, out: &mut Vec<(PathBuf, bool)>) -> Result<()> {
    let graph = files::has_ts_graph(dir) || dir.join("WORKSPACE.ts").is_file();
    if graph || dir.join("build.ts").is_file() && dir.join("Cargo.toml").is_file() {
        out.push((dir.to_owned(), graph));
    }
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        if ent.file_type()?.is_dir()
            && !files::ignored(&ent.path())
            && !ent.file_name().to_string_lossy().starts_with('.')
            && !matches!(
                ent.file_name().to_str(),
                Some("dist" | "out" | "vendor" | "repos")
            )
        {
            projects(&ent.path(), out)?;
        }
    }
    Ok(())
}

// Keep a matching source SDK for go-to-definition. Otherwise use a private
// copy of the CLI's SDK, including when init left an older version on disk.
fn editor_sources(dir: &Path, graph: bool) -> Result<(&Path, Vec<PathBuf>)> {
    if graph {
        // One module tree per scan root. Imports determine the visible names.
        return Ok((Path::new("."), vec![]));
    }
    let (name, source) = ("anvix.d.ts", sdk::CARGO_DECLARATIONS);
    for parent in dir.ancestors() {
        if parent.as_os_str().is_empty() {
            break;
        }
        let matches = |file: &str, content: &str| {
            fs::read(parent.join(file)).is_ok_and(|v| v == content.as_bytes())
        };
        if matches(name, source) {
            return Ok((parent, vec![PathBuf::from(name)]));
        }
    }
    let folder = Path::new(".anvix/editor");
    ensure!(
        !Path::new(".anvix").is_symlink() && !folder.is_symlink(),
        "refusing symlinked editor directory"
    );
    fs::create_dir_all(folder)?;
    let path = folder.join(name);
    write(&path, source)?;
    Ok((Path::new("."), vec![path]))
}

fn signature(config: &Value) -> Result<String> {
    Ok(format!(
        "Anvix build scripts ({})",
        &config_digest(config)?[..16]
    ))
}

fn owned(path: &Path) -> Result<bool> {
    if path.is_symlink() {
        return Ok(false);
    }
    if !path.try_exists()? {
        return Ok(true);
    }
    let Ok(mut config) = serde_json::from_slice::<Value>(&fs::read(path)?) else {
        return Ok(false);
    };
    // Recognize both exact starter configs previously written by anvix init.
    let mut starter: Value = serde_json::from_str(sdk::TEMPLATE)?;
    if config == starter {
        return Ok(true);
    }
    starter["include"] = json!(["BUILD.ts", "rules.ts", "rules/**/*.ts"]);
    starter["compilerOptions"]["noEmit"] = true.into();
    if config == starter {
        return Ok(true);
    }
    let Some(marker) = config.as_object_mut().and_then(|o| o.remove("display")) else {
        return Ok(false);
    };
    Ok(marker == signature(&config)?)
}

pub fn generate(dir: &Path, graph: bool) -> Result<()> {
    generate_project(dir, graph, &workspace::npm::Packages::default())
}

fn generate_project(dir: &Path, graph: bool, npm: &workspace::npm::Packages) -> Result<()> {
    let (base, sources) = editor_sources(dir, graph)?;
    let depth = dir.strip_prefix(base)?.components().count();
    let root = if depth == 0 {
        ".".to_owned()
    } else {
        vec![".."; depth].join("/")
    };
    let entry = if graph { "BUILD.ts" } else { "build.ts" };
    let mut files = vec![];
    if dir.join(entry).is_file() {
        files.push(PathBuf::from(entry));
    }
    if graph && dir.join("WORKSPACE.ts").is_file() {
        files.push("WORKSPACE.ts".into());
    }
    files.extend(sources.iter().map(|source| Path::new(&root).join(source)));
    let template: Value = serde_json::from_str(sdk::TEMPLATE)?;
    let mut config = json!({
        "compilerOptions":template["compilerOptions"],
        "files":files,
        "include":["rules/**/*.ts"]
    });
    if fs::read(base.join("template.json")).is_ok_and(|v| v == sdk::TEMPLATE.as_bytes()) {
        config["extends"] = json!(Path::new(&root).join("template.json"));
        config["compilerOptions"] = json!({});
    }
    if graph {
        let modules = if sdk::MODULES.iter().all(|(name, text)| {
            fs::read(base.join("sdk/modules").join(name)).is_ok_and(|v| v == text.as_bytes())
        }) {
            Path::new(&root).join("sdk/modules")
        } else {
            let folder = base.join(".anvix/editor/modules");
            for &(name, text) in sdk::MODULES {
                let path = folder.join(name);
                let parent = path.parent().unwrap();
                ensure!(
                    !parent.ancestors().any(Path::is_symlink),
                    "refusing symlinked editor directory"
                );
                fs::create_dir_all(parent)?;
                write(&path, text)?;
            }
            Path::new(&root).join(folder.strip_prefix(base)?)
        };
        config["compilerOptions"]["paths"] = json!({"anvix/*":[modules.join("*.ts")]});
        for (name, path) in &npm.types {
            config["compilerOptions"]["paths"][name] = json!([Path::new(&root)
                .join(".anvix/editor")
                .join(&npm.digest)
                .join(path)]);
        }
        config["include"] = json!(["rules/**/*.ts", modules.join("**/*.ts")]);
    }
    config["compilerOptions"]["noEmit"] = true.into();
    config["compilerOptions"]["rootDir"] = root.into();
    config["compilerOptions"]["moduleDetection"] = "force".into();
    config["display"] = signature(&config)?.into();
    let mut dest = dir.join("tsconfig.json");
    if !owned(&dest)? {
        dest = dir.join("tsconfig.anvix.json");
        ensure!(owned(&dest)?, "refusing to overwrite {}", dest.display());
        eprintln!(
            "Kept {}. Use {} as a separate project or extend it in your tsconfig.json.",
            dir.join("tsconfig.json").display(),
            dest.display()
        );
    }
    write(
        &dest,
        &format!("{}\n", serde_json::to_string_pretty(&config)?),
    )
}

pub fn run(directory: Option<PathBuf>) -> Result<()> {
    if let Some(path) = directory {
        env::set_current_dir(path)?;
    }
    let mut packages = vec![];
    projects(Path::new("."), &mut packages)?;
    ensure!(
        !packages.is_empty(),
        "no WORKSPACE.ts, BUILD.ts or Cargo build.ts found"
    );
    packages.sort();
    let npm = if frontend::workspace_file()?.is_some() {
        ensure!(
            !Path::new(".anvix").is_symlink(),
            "refusing symlinked editor directory"
        );
        fs::create_dir_all(".anvix")?;
        let (_lock, _index) = workspace()?;
        let npm = workspace::load()?.npm;
        for (name, body) in &npm.declarations {
            let file = Path::new(".anvix/editor").join(&npm.digest).join(name);
            ensure!(
                !file.ancestors().any(Path::is_symlink),
                "refusing symlinked npm declaration"
            );
            fs::create_dir_all(file.parent().unwrap())?;
            write(&file, body)?;
        }
        npm
    } else {
        Default::default()
    };
    for (dir, graph) in &packages {
        generate_project(dir, *graph, &npm)?;
    }
    println!("Checked {} Anvix editor projects", packages.len());
    Ok(())
}
