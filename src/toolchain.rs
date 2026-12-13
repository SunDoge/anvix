use super::*;

pub fn compiler() -> Result<PathBuf> {
    if let Some(path) = env::var_os("TSRS") {
        return PathBuf::from(path)
            .canonicalize()
            .context("invalid TSRS path");
    }
    let bundled = env::current_exe()?
        .with_file_name("libexec")
        .join("tsrs/tsrs");
    if bundled.is_file() {
        return Ok(bundled);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("node_modules/@tsrs/linux-x64-gnu/tsrs")
        .canonicalize()
        .context("run npm ci at repository root or set TSRS")
}

// tsrs resolves standard library declarations relative to its executable.
// Sort by filename so relocating the complete compiler preserves its identity.
fn libraries(ts: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut libs = BTreeMap::new();
    for entry in fs::read_dir(ts.parent().context("invalid compiler path")?)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with("lib.") && name.ends_with(".d.ts") {
            libs.insert(name.to_owned(), entry.path());
        }
    }
    Ok(libs)
}

pub fn fingerprint(ts: &Path) -> Result<String> {
    let mut libs = BTreeMap::new();
    for (name, path) in libraries(ts)? {
        libs.insert(name, hash(&path)?);
    }
    key((hash(ts)?, libs))
}

pub fn bundle(dest: &Path, ts: &Path) -> Result<()> {
    let libs = libraries(ts)?;
    ensure!(
        libs.contains_key("lib.es2022.d.ts"),
        "expected a native tsrs distribution with lib.es2022.d.ts"
    );
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    let bin = stage.path().join("libexec/tsrs");
    fs::create_dir_all(&bin)?;
    fs::copy(env::current_exe()?, stage.path().join("anvix"))?;
    fs::copy(ts, bin.join("tsrs"))?;
    for (name, path) in libs {
        fs::copy(path, bin.join(name))?;
    }
    for name in ["LICENSE", "NOTICE.txt", "package.json"] {
        let src = ts.with_file_name(name);
        if src.is_file() {
            fs::copy(src, bin.join(name))?;
        }
    }
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        stage.path(),
        rustix::fs::CWD,
        dest,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .with_context(|| format!("bundle requires a new directory: {}", dest.display()))?;
    println!("{}", dest.join("anvix").display());
    Ok(())
}

// Probe the executable itself: a mise shim may exist even when no version
// is active for this directory.
pub fn list(json: bool) -> Result<()> {
    use rayon::prelude::*;
    #[derive(Serialize)]
    struct Installed {
        path: PathBuf,
        version: String,
    }
    let tools = [
        "rustc", "cargo", "gcc", "g++", "clang", "clang++", "python3", "uv", "go", "zig", "java",
        "javac", "jar", "dotnet", "dart", "node", "npm", "pnpm", "bun", "deno", "perl", "tclsh",
        "bash", "protoc", "buf", "flatc", "tsrs",
    ];
    let installed: BTreeMap<_, _> = tools
        .par_iter()
        .filter_map(|&name| {
            let path = if name == "tsrs" {
                compiler().ok()?
            } else {
                find(name).ok()?
            };
            let mut cmd = Command::new(&path);
            match name {
                "go" | "zig" => {
                    cmd.arg("version");
                }
                "perl" => {
                    cmd.args(["-e", "print $^V"]);
                }
                "tclsh" => {
                    use std::io::{Seek, Write};
                    let mut input = tempfile::tempfile().ok()?;
                    writeln!(input, "puts [info patchlevel]").ok()?;
                    input.rewind().ok()?;
                    cmd.stdin(input);
                }
                _ => {
                    cmd.arg("--version");
                }
            }
            let output = cmd.output().ok()?;
            if !output.status.success() {
                return None;
            }
            let bytes = if output.stdout.is_empty() {
                output.stderr
            } else {
                output.stdout
            };
            let version = String::from_utf8_lossy(&bytes)
                .lines()
                .find(|s| !s.trim().is_empty())?
                .trim()
                .to_owned();
            Some((name, Installed { path, version }))
        })
        .collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&installed)?);
    } else {
        for (name, tool) in installed {
            println!("{name:10} {:40} {}", tool.version, tool.path.display());
        }
    }
    Ok(())
}
