use super::*;

pub fn bundle(dest: &Path) -> Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    fs::copy(env::current_exe()?, stage.path().join("anvix"))?;
    fs::write(
        stage.path().join("tsrs-LICENSE"),
        include_bytes!("../notices/tsrs-LICENSE"),
    )?;
    fs::write(
        stage.path().join("tsrs-NOTICE"),
        include_bytes!("../notices/tsrs-NOTICE"),
    )?;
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
            if name == "tsrs" {
                return Some((
                    name,
                    Installed {
                        path: env::current_exe().ok()?,
                        version: format!("embedded TypeScript {}", tsrs_core::version()),
                    },
                ));
            }
            let path = find(name).ok()?;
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
