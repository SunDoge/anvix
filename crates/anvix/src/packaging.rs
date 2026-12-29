//! Resolve package tools and run graph-backed CLI commands.
use super::*;
mod updates;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
};

pub fn backend(tool: Option<&str>) -> Result<(PathBuf, String)> {
    let mut fingerprint = toolchain::compiler_fingerprint()?;
    let mut exe = PathBuf::new();
    if let Some(tool) = tool {
        exe = find(tool)?;
        fingerprint = key("package-tool", (fingerprint, hash(&exe)?))?;
    }
    Ok((exe, fingerprint))
}

#[derive(Clone, Copy, PartialEq)]
enum Checksum {
    Sha256,
    Blake3,
}

impl Checksum {
    fn parse(list: &str) -> Result<Vec<Self>> {
        let mut selected = Vec::new();
        for name in list.split(',').map(str::trim) {
            let algorithm = match name {
                "sha256" => Self::Sha256,
                "blake3" => Self::Blake3,
                _ => bail!("invalid --checksums value {name:?}, expected sha256 or blake3"),
            };
            ensure!(
                !selected.contains(&algorithm),
                "duplicate --checksums value {name}"
            );
            selected.push(algorithm);
        }
        Ok(selected)
    }

    fn filename(self, file: &str) -> String {
        match self {
            Self::Sha256 => format!("{file}.sha256"),
            Self::Blake3 => format!("{file}.blake3"),
        }
    }
}

// Both sha256sum and b3sum prefix escaped records with a backslash.
fn write_digest(mut out: impl Write, digest: &str, file: &str) -> Result<()> {
    if file.contains(['\\', '\n', '\r']) {
        let escaped = file
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r");
        writeln!(out, "\\{digest}  {escaped}")?;
    } else {
        writeln!(out, "{digest}  {file}")?;
    }
    Ok(())
}

// The selection is an export option, independent of the build and its cache key.
fn prepare(
    path: &Path,
    out: &Path,
    file: &str,
    builtin: bool,
    checksums: &[Checksum],
) -> Result<Vec<(tempfile::NamedTempFile, String)>> {
    let mut src = File::open(path)?;
    let mut package = tempfile::NamedTempFile::new_in(out)?;
    let mut sha = (!builtin && checksums.contains(&Checksum::Sha256)).then(Sha256::new);
    let mut blake = checksums
        .contains(&Checksum::Blake3)
        .then(blake3::Hasher::new);
    if sha.is_none() && blake.is_none() {
        // Built-in packagers already cache the SHA-256 record.
        io::copy(&mut src, &mut package)?;
    } else {
        let mut buf = [0; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            package.write_all(&buf[..n])?;
            if let Some(h) = &mut sha {
                h.update(&buf[..n]);
            }
            if let Some(h) = &mut blake {
                h.update(&buf[..n]);
            }
        }
    }
    let mode = platform::mode(&src.metadata()?) & 0o111;
    platform::set_mode(package.as_file(), 0o644 | mode)?;
    let mut sidecars = Vec::new();
    for algorithm in checksums {
        let name = algorithm.filename(file);
        let mut tmp = tempfile::NamedTempFile::new_in(out)?;
        match algorithm {
            Checksum::Sha256 if builtin => {
                io::copy(&mut File::open(path.with_file_name(&name))?, &mut tmp)?;
            }
            Checksum::Sha256 => {
                write_digest(&mut tmp, &hex::encode(sha.take().unwrap().finalize()), file)?
            }
            Checksum::Blake3 => {
                write_digest(&mut tmp, &blake.as_ref().unwrap().finalize().to_hex(), file)?
            }
        }
        platform::set_mode(tmp.as_file(), 0o644)?;
        sidecars.push((tmp, name));
    }
    sidecars.insert(0, (package, file.to_owned()));
    Ok(sidecars)
}

pub fn codec(name: &str) -> Result<anvix_delta::Algorithm> {
    match name {
        "bsdiff" => Ok(anvix_delta::Algorithm::Bsdiff),
        "zstd" => Ok(anvix_delta::Algorithm::Zstd),
        _ => bail!("invalid delta algorithm {name:?}, expected bsdiff or zstd"),
    }
}

// Reuse one scheduler and workspace lock for the matrix. Collect every result
// before publishing so a failed cross-build cannot leave a partial release.
pub fn export(
    analysis: cli::Analysis,
    out: &Path,
    algorithms: &str,
    delta_from: Option<&Path>,
    delta_algorithm: Option<&str>,
    update: cli::UpdateOptions,
) -> Result<()> {
    let checksums = Checksum::parse(algorithms)?;
    let delta = match (delta_from, delta_algorithm) {
        (None, None) => None,
        (Some(base), Some(name)) => Some((base, name, codec(name)?)),
        _ => bail!("--delta-from and --delta-algorithm must be supplied together"),
    };
    let cli::Analysis {
        mut selection,
        cross,
    } = analysis;
    let signing = updates::Signing::load(update, delta.is_some())?;
    if let Some(dir) = selection.targets.first()
        && !dir.starts_with(':')
        && !dir.starts_with("//")
        && Path::new(dir).is_dir()
    {
        env::set_current_dir(selection.targets.remove(0))?;
    }
    if let Some((base, _, _)) = delta {
        ensure!(
            base.is_file(),
            "expected previous package file: {}",
            base.display()
        );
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
    let mut filenames = std::collections::BTreeSet::new();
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
        for (name, product) in graph.roots.iter().zip(products) {
            let builtin = graph.nodes[graph.actual(name)].kind.is_builtin_package();
            let file = product
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .context("invalid package filename")?
                .to_owned();
            for name in
                std::iter::once(file.clone()).chain(checksums.iter().map(|c| c.filename(&file)))
            {
                ensure!(
                    filenames.insert(name.clone()),
                    "duplicate package filename {name}, use a platform-specific out"
                );
            }
            outputs.insert(file, (name.clone(), product.path, builtin));
        }
        session.finish();
    }
    if signing.is_some() {
        ensure!(
            outputs.len() == 1,
            "signed updates require exactly one package output"
        );
    }
    fs::create_dir_all(out)?;
    // Finish delta generation before publishing either artifact. Keep the
    // previous release available even when the caller reuses an output dir.
    let mut patch_file = None;
    let _stage = if let Some((base, algorithm, codec)) = delta {
        ensure!(
            outputs.len() == 1,
            "--delta-from requires exactly one package output"
        );
        let (file, (label, path, _)) = outputs.first_key_value().unwrap();
        let patch = format!("{file}.{algorithm}.avdelta");
        let base = base.canonicalize()?;
        for name in [file, &patch] {
            for candidate in
                std::iter::once(name.clone()).chain(checksums.iter().map(|c| c.filename(name)))
            {
                ensure!(
                    out.join(candidate).canonicalize().ok().as_ref() != Some(&base),
                    "refusing to overwrite delta base"
                );
            }
        }
        let stage = tempfile::tempdir_in(out)?;
        let dest = stage.path().join(&patch);
        anvix_delta::create(base, path, &dest, codec)?;
        patch_file = Some(patch.clone());
        outputs.insert(patch, (label.clone(), dest, false));
        Some(stage)
    } else {
        None
    };
    let mut prepared = Vec::new();
    let publish = |tmp: tempfile::NamedTempFile, file: String| -> Result<()> {
        tmp.persist(out.join(&file))?;
        if let Some((name, _, _)) = outputs.get(&file) {
            progress::artifact(name, &out.join(file));
        }
        Ok(())
    };
    for (file, (_, path, builtin)) in &outputs {
        let files = prepare(path, out, file, *builtin, &checksums)?;
        if signing.is_some() {
            prepared.extend(files);
        } else {
            for (tmp, file) in files {
                publish(tmp, file)?;
            }
        }
    }
    if let Some(signing) = signing {
        let full = outputs
            .keys()
            .find(|name| Some(*name) != patch_file.as_ref())
            .context("missing full package")?;
        let extra = signing.sign(out, &prepared, full, patch_file.as_deref(), delta)?;
        for (tmp, file) in prepared {
            publish(tmp, file)?;
        }
        for (tmp, file) in extra {
            tmp.persist(out.join(&file))?;
            progress::artifact("update", &out.join(file));
        }
    }
    Ok(())
}

pub fn inspect(
    analysis: cli::Analysis,
    json: bool,
    libs: bool,
    diff: Option<String>,
    why: Option<String>,
) -> Result<()> {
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
    let mut graph = graph::Graph::selected(
        &selection.targets,
        if libs { "inspect" } else { "build" },
        cross.as_ref(),
        &scope,
        release,
    )?;
    let inspection = if libs {
        None
    } else {
        Some(inspect::Inspection::prepare(
            &mut graph,
            release,
            cross.as_ref(),
            diff,
            why,
        )?)
    };
    let node = &graph.nodes[graph.actual(&graph.roots[0])];
    let products = scheduler::runtime()?.block_on(async {
        engine::Engine::new()
            .await
            .build(&graph, release, false)
            .await
    })?;
    let path = &products[0].path;
    if let Some(inspection) = inspection {
        inspection.report(path, json)?;
        session.finish();
        return Ok(());
    }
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
