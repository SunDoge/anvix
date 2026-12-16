//! Resolve package tools and run graph-backed CLI commands.
use super::*;
use std::{fs::File, io};

pub fn backend(tool: Option<&str>) -> Result<(PathBuf, String)> {
    let mut fingerprint = toolchain::compiler_fingerprint()?;
    let mut exe = PathBuf::new();
    if let Some(tool) = tool {
        exe = find(tool)?;
        fingerprint = key("package-tool", (fingerprint, hash(&exe)?))?;
    }
    Ok((exe, fingerprint))
}

// Reuse one scheduler and workspace lock for the matrix. Collect every result
// before publishing so a failed cross-build cannot leave a partial release.
pub fn export(analysis: cli::Analysis, out: &Path) -> Result<()> {
    let cli::Analysis {
        mut selection,
        cross,
    } = analysis;
    if let Some(dir) = selection.targets.first()
        && !dir.starts_with(':')
        && !dir.starts_with("//")
        && Path::new(dir).is_dir()
    {
        env::set_current_dir(selection.targets.remove(0))?;
    }
    scheduler::select(selection.jobs)?;
    let release = selection.release || !selection.debug;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".to_owned())),
    };
    let targets: Vec<_> = selection
        .targets
        .into_iter()
        .map(|s| if graph::valid(&s) { format!(":{s}") } else { s })
        .collect();
    let matrix: Vec<_> = match cross.target {
        Some(list) => list
            .split(',')
            .map(|target| Cross::new(target, cross.zig, cross.glibc.as_deref()).map(Some))
            .collect::<Result<_>>()?,
        None => vec![None],
    };
    fs::create_dir_all(".anvix")?;
    let (_lock, _index) = workspace()?;
    let runtime = scheduler::runtime()?;
    let mut outputs = BTreeMap::new();
    for platform in matrix {
        let session = trace::Session::start(
            "package",
            &targets,
            release,
            false,
            false,
            scheduler::jobs(),
        );
        let graph =
            graph::Graph::selected(&targets, "package", platform.as_ref(), &scope, release)?;
        let products = runtime.block_on(async {
            engine::Engine::new()
                .await
                .build(&graph, release, false)
                .await
        })?;
        for (name, product) in graph.roots.into_iter().zip(products) {
            let file = product
                .path
                .file_name()
                .context("missing package filename")?
                .to_owned();
            ensure!(
                outputs.insert(file, (name, product.path)).is_none(),
                "duplicate package filename, use a platform-specific out"
            );
        }
        session.finish();
    }
    fs::create_dir_all(out)?;
    for (file, (name, path)) in outputs {
        let dest = out.join(&file);
        for src in [
            path.clone(),
            path.with_file_name(format!("{}.sha256", file.to_string_lossy())),
        ] {
            let mut tmp = tempfile::NamedTempFile::new_in(out)?;
            io::copy(&mut File::open(&src)?, &mut tmp)?;
            let mode = platform::mode(&src.metadata()?) & 0o111;
            platform::set_mode(tmp.as_file(), 0o644 | mode)?;
            tmp.persist(out.join(src.file_name().unwrap()))?;
        }
        progress::artifact(&name, &dest);
    }
    Ok(())
}

pub fn inspect(analysis: cli::Analysis, json: bool) -> Result<()> {
    let cli::Analysis {
        mut selection,
        cross,
    } = analysis;
    if let Some(dir) = selection.targets.first()
        && !dir.starts_with(':')
        && !dir.starts_with("//")
        && Path::new(dir).is_dir()
    {
        env::set_current_dir(selection.targets.remove(0))?;
    }
    scheduler::select(selection.jobs)?;
    ensure!(selection.targets.len() == 1, "inspect expects one target");
    if graph::valid(&selection.targets[0]) {
        selection.targets[0].insert(0, ':');
    }
    let release = selection.release || !selection.debug;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".into())),
    };
    let cross = cross
        .target
        .as_deref()
        .map(|target| Cross::new(target, cross.zig, cross.glibc.as_deref()))
        .transpose()?;
    fs::create_dir_all(".anvix")?;
    let (_lock, _index) = workspace()?;
    let session = trace::Session::start(
        "inspect",
        &selection.targets,
        release,
        false,
        false,
        scheduler::jobs(),
    );
    let graph = graph::Graph::selected(
        &selection.targets,
        "inspect",
        cross.as_ref(),
        &scope,
        release,
    )?;
    let node = &graph.nodes[graph.actual(&graph.roots[0])];
    let products = scheduler::runtime()?.block_on(async {
        engine::Engine::new()
            .await
            .build(&graph, release, false)
            .await
    })?;
    let path = &products[0].path;
    let report = runtime_libs::inspect(path, node.kind.is_app())?;
    if json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        println!("{}", report.binary);
        for item in report.libraries {
            println!(
                "{:13} {} {} <- {}",
                item.kind,
                item.name,
                item.sdk.unwrap_or_default(),
                item.required_by.into_iter().collect::<Vec<_>>().join(", ")
            );
        }
    }
    session.finish();
    Ok(())
}
