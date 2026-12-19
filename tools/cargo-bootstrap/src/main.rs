//! Prepare Cargo's directory replacement for the pinned Buck2 Git source
//! without building Anvix or downloading the complete Git tree.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use toml::{Table, Value};

const URL: &str = "https://github.com/facebook/buck2";
const SOURCE: &str = "anvix-buck2";

fn read_toml(path: &Path) -> Result<Table> {
    toml::from_str(&fs::read_to_string(path)?).with_context(|| path.display().to_string())
}

fn text<'a>(table: &'a Table, key: &str) -> Result<&'a str> {
    table
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("missing {key}"))
}

fn table<'a>(parent: &'a Table, key: &str) -> Result<&'a Table> {
    parent
        .get(key)
        .and_then(Value::as_table)
        .with_context(|| format!("missing {key}"))
}

fn inherited(value: &Value) -> bool {
    value
        .as_table()
        .and_then(|v| v.get("workspace"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn dependencies(manifest: &mut Table, workspace: &Table, depth: usize) -> Result<()> {
    for kind in ["dependencies", "build-dependencies", "dev-dependencies"] {
        let Some(deps) = manifest.get_mut(kind).and_then(Value::as_table_mut) else {
            continue;
        };
        for (name, value) in deps {
            if !inherited(value) {
                continue;
            }
            let original = workspace
                .get(name)
                .with_context(|| format!("missing workspace dependency {name}"))?;
            let mut resolved = match original {
                Value::String(version) => {
                    Table::from_iter([("version".into(), Value::String(version.clone()))])
                }
                Value::Table(spec) => spec.clone(),
                _ => anyhow::bail!("invalid workspace dependency {name}"),
            };
            if let Some(Value::String(path)) = resolved.get_mut("path") {
                *path = format!("{}{path}", "../".repeat(depth));
            }
            let local = value.as_table().unwrap();
            for (key, val) in local {
                match key.as_str() {
                    "workspace" => {}
                    "features" => {
                        let features = resolved
                            .entry(key.clone())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        let features = features
                            .as_array_mut()
                            .context("invalid inherited features")?;
                        for feature in val.as_array().context("invalid local features")? {
                            if !features.contains(feature) {
                                features.push(feature.clone());
                            }
                        }
                    }
                    "optional" => {
                        resolved.insert(key.clone(), val.clone());
                    }
                    "default-features" => {
                        // Cargo does not allow a member to disable features enabled by the workspace.
                        if resolved.get(key).and_then(Value::as_bool) == Some(false) {
                            resolved.insert(key.clone(), val.clone());
                        }
                    }
                    _ => anyhow::bail!("unsupported inherited dependency key {key} on {name}"),
                }
            }
            *value = Value::Table(resolved);
        }
    }
    Ok(())
}

fn normalize(mut manifest: Table, workspace: &Table, path: &Path) -> Result<Table> {
    let package = manifest
        .get_mut("package")
        .and_then(Value::as_table_mut)
        .context("missing package")?;
    let defaults = table(workspace, "package")?;
    for (key, value) in package {
        if inherited(value) {
            ensure!(
                !matches!(key.as_str(), "readme" | "license-file"),
                "workspace-relative package file {key} needs explicit materialization"
            );
            *value = defaults
                .get(key)
                .with_context(|| format!("missing workspace package field {key}"))?
                .clone();
        }
    }
    ensure!(
        !manifest["package"]
            .as_table()
            .unwrap()
            .contains_key("workspace"),
        "explicit nested workspace is unsupported"
    );
    if manifest.get("lints").is_some_and(inherited) {
        manifest.insert(
            "lints".into(),
            Value::Table(table(workspace, "lints")?.clone()),
        );
    }
    let defaults = table(workspace, "dependencies")?;
    dependencies(&mut manifest, defaults, path.components().count())?;
    if let Some(targets) = manifest.get_mut("target").and_then(Value::as_table_mut) {
        for (_, target) in targets.iter_mut() {
            dependencies(
                target.as_table_mut().context("invalid target table")?,
                defaults,
                path.components().count(),
            )?;
        }
    }
    ensure!(
        !manifest.contains_key("workspace"),
        "nested workspace is unsupported"
    );
    Ok(manifest)
}

fn checksums(dir: &Path, root: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
    for item in fs::read_dir(dir)? {
        let entry = item?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            checksums(&path, root, files)?;
        } else {
            ensure!(kind.is_file(), "unexpected file type in {}", path.display());
            let relative = path
                .strip_prefix(root)?
                .components()
                .map(|c| c.as_os_str().to_str().context("invalid source path"))
                .collect::<Result<Vec<_>>>()?
                .join("/");
            let bytes = fs::read(&path)?;
            files.insert(relative, hex::encode(Sha256::digest(bytes)));
        }
    }
    Ok(())
}

fn snapshot(commit: &str, paths: &[String], tmp: &Path, dest: &Path) -> Result<()> {
    let repo: anvix_sources::Repository = serde_json::from_value(serde_json::json!({
        "url": URL, "commit": commit, "sparse": paths,
    }))?;
    repo.validate()?;
    fs::create_dir(dest)?;
    repo.export("buck2", tmp, dest)
}

fn main() -> Result<()> {
    let root = std::env::current_dir()?;
    let lock = read_toml(&root.join("Cargo.lock"))?;
    let mut packages = BTreeMap::new();
    let mut sources = BTreeSet::new();
    for entry in lock
        .get("package")
        .and_then(Value::as_array)
        .context("missing Cargo.lock packages")?
    {
        let p = entry.as_table().context("invalid Cargo.lock package")?;
        if let Some(source) = p.get("source").and_then(Value::as_str)
            && source.starts_with(&format!("git+{URL}?rev="))
        {
            let name = text(p, "name")?;
            let version = text(p, "version")?;
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    && !version.is_empty()
                    && version
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')),
                "invalid locked Buck2 package name or version"
            );
            sources.insert(source.to_owned());
            ensure!(
                packages
                    .insert(name.to_owned(), version.to_owned())
                    .is_none(),
                "duplicate Buck2 package"
            );
        }
    }
    ensure!(
        sources.len() == 1 && !packages.is_empty(),
        "expected one pinned Buck2 Git source"
    );
    let source = sources.first().unwrap();
    let (identity, commit) = source
        .split_once('#')
        .context("missing locked Git revision")?;
    let rev = identity
        .strip_prefix(&format!("git+{URL}?rev="))
        .context("expected explicit Buck2 revision")?;
    ensure!(
        rev == commit && commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "Buck2 requires a full locked commit"
    );

    let base = root.join(".anvix/cargo-sources");
    fs::create_dir_all(&base)?;
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("lock"))?;
    guard.lock()?;
    let key = blake3::hash(&serde_json::to_vec(&(
        blake3::hash(include_bytes!("main.rs")).to_hex().to_string(),
        source,
        &packages,
    ))?)
    .to_hex()
    .to_string();
    let dest = base.join(&key);
    if !dest.is_dir() {
        fs::create_dir_all(root.join(".anvix/external"))?;
        let seed = tempfile::tempdir_in(root.join(".anvix/external"))?;
        let seed_tree = seed.path().join("tree");
        snapshot(
            commit,
            &["allocative/allocative".into()],
            seed.path(),
            &seed_tree,
        )?;
        let manifest = read_toml(&seed_tree.join("Cargo.toml"))?;
        let workspace = table(&manifest, "workspace")?;
        let dependencies = table(workspace, "dependencies")?;
        let dirs = packages
            .keys()
            .map(|name| {
                let spec = table(dependencies, name)?;
                Ok((name.clone(), text(spec, "path")?.to_owned()))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let checkout = tempfile::tempdir_in(root.join(".anvix/external"))?;
        let tree = checkout.path().join("tree");
        snapshot(
            commit,
            &dirs.values().cloned().collect::<Vec<_>>(),
            checkout.path(),
            &tree,
        )?;
        let stage = tempfile::tempdir_in(&base)?;
        for (name, path) in dirs {
            let from = tree.join(&path);
            let manifest = normalize(
                read_toml(&from.join("Cargo.toml"))?,
                workspace,
                Path::new(&path),
            )?;
            let package = table(&manifest, "package")?;
            ensure!(
                text(package, "name")? == name && text(package, "version")? == packages[&name],
                "locked package mismatch for {name}"
            );
            let to = stage.path().join(format!("{name}-{}", packages[&name]));
            fs::create_dir(&to)?;
            anvix_sources::export_files(&from, &to)?;
            fs::write(to.join("Cargo.toml"), toml::to_string(&manifest)?)?;
            let mut files = BTreeMap::new();
            ensure!(
                !to.join(".cargo-checksum.json").exists(),
                "unexpected vendoring metadata in {name}"
            );
            checksums(&to, &to, &mut files)?;
            fs::write(
                to.join(".cargo-checksum.json"),
                serde_json::to_vec(&serde_json::json!({"files":files,"package":null}))?,
            )?;
        }
        fs::rename(stage.path(), &dest)?;
        eprintln!("Prepared {} Buck2 crates at {commit}", packages.len());
    }
    let source_table = Table::from_iter([
        (
            identity.to_owned(),
            Value::Table(Table::from_iter([
                ("git".into(), Value::String(URL.into())),
                ("rev".into(), Value::String(rev.into())),
                ("replace-with".into(), Value::String(SOURCE.into())),
            ])),
        ),
        (
            SOURCE.into(),
            Value::Table(Table::from_iter([(
                "directory".into(),
                Value::String(dest.to_str().context("invalid cache path")?.into()),
            )])),
        ),
    ]);
    let config = toml::to_string(&Table::from_iter([(
        "source".into(),
        Value::Table(source_table),
    )]))?;
    let config_path = base.join("config.toml");
    if fs::read(&config_path).ok().as_deref() != Some(config.as_bytes()) {
        publish(&config_path, config.as_bytes())?;
    }
    publish(&base.join("ready"), key.as_bytes())?;
    Ok(())
}

fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_workspace_fields_and_preserves_dependency_features() {
        let workspace = toml::from_str(r#"
            [package]
            version = "1.2.3"
            edition = "2024"
            [dependencies]
            util = { path = "lib/util", version = "1", features = ["base"], default-features = false }
            serde = "1"
            [lints.rust]
            unsafe_code = "forbid"
        "#).unwrap();
        let manifest = toml::from_str(
            r#"
            [package]
            name = "test"
            version.workspace = true
            edition.workspace = true
            [dependencies]
            util = { workspace = true, features = ["extra"], optional = true }
            [target.'cfg(unix)'.build-dependencies]
            serde.workspace = true
            [lints]
            workspace = true
        "#,
        )
        .unwrap();
        let normalized = normalize(manifest, &workspace, Path::new("app/test")).unwrap();
        assert_eq!(normalized["package"]["version"].as_str(), Some("1.2.3"));
        let dep = &normalized["dependencies"]["util"];
        assert_eq!(dep["path"].as_str(), Some("../../lib/util"));
        assert_eq!(dep["features"].as_array().unwrap().len(), 2);
        assert_eq!(dep["optional"].as_bool(), Some(true));
        assert_eq!(dep["default-features"].as_bool(), Some(false));
        assert_eq!(
            normalized["target"]["cfg(unix)"]["build-dependencies"]["serde"]["version"].as_str(),
            Some("1")
        );
        assert_eq!(
            normalized["lints"]["rust"]["unsafe_code"].as_str(),
            Some("forbid")
        );
    }
}
