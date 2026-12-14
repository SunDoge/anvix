use anyhow::{Context as _, Result, ensure};
use glob::{MatchOptions, Pattern};
use std::{
    fs,
    path::{Component, Path},
};

pub fn safe(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && Path::new(s)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "expected project-relative path: {s}"
    );
    Ok(())
}

// Case-insensitive volumes can match the legacy Cargo build.ts as BUILD.ts.
pub fn has_graph(dir: &Path) -> bool {
    if !dir.join("BUILD.ts").is_file() {
        return false;
    }
    if cfg!(any(windows, target_os = "macos")) && dir.join("build.ts").is_file() {
        return dir
            .read_dir()
            .is_ok_and(|entries| entries.flatten().any(|e| e.file_name() == "BUILD.ts"));
    }
    true
}

pub fn ignored(path: &Path) -> bool {
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                ".git"
                    | ".venv"
                    | ".zig-cache"
                    | "zig-out"
                    | ".dart_tool"
                    | ".gradle"
                    | "__pycache__"
                    | ".pytest_cache"
                    | ".anvix"
                    | "target"
                    | "node_modules"
            )
        )
    })
}

// Walk real directories only. A glob is local to a package, even for **.
pub fn glob(pkg: &Path, include: Vec<String>, exclude: Vec<String>) -> Result<Vec<String>> {
    expand(pkg, include, exclude, true)
}

pub fn external_glob(
    root: &Path,
    include: Vec<String>,
    exclude: Vec<String>,
) -> Result<Vec<String>> {
    expand(root, include, exclude, false)
}

fn expand(
    pkg: &Path,
    include: Vec<String>,
    exclude: Vec<String>,
    local: bool,
) -> Result<Vec<String>> {
    fn patterns(raw: Vec<String>) -> Result<Vec<Pattern>> {
        raw.into_iter()
            .map(|s| {
                safe(&s)?;
                Ok(Pattern::new(&s)?)
            })
            .collect()
    }
    fn visit(
        root: &Path,
        dir: &Path,
        inc: &[Pattern],
        exc: &[Pattern],
        result: &mut Vec<String>,
        local: bool,
    ) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let p = entry.path();
            let rel = p.strip_prefix(root)?;
            if local && ignored(rel) {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir()
                && (!local || (!p.join("BUILD.ts").exists() && !p.join(".anvixroot").exists()))
            {
                visit(root, &p, inc, exc, result, local)?;
            } else if ty.is_file() {
                let matches = |pat: &Pattern| {
                    pat.matches_path_with(
                        rel,
                        MatchOptions {
                            require_literal_separator: true,
                            require_literal_leading_dot: true,
                            case_sensitive: true,
                        },
                    )
                };
                if inc.iter().any(matches) && !exc.iter().any(matches) {
                    result.push(rel.to_str().context("non-UTF8 source path")?.into());
                }
            }
        }
        Ok(())
    }
    let root = Path::new(".").join(pkg);
    let mut files = vec![];
    visit(
        &root,
        &root,
        &patterns(include)?,
        &patterns(exclude)?,
        &mut files,
        local,
    )?;
    files.sort();
    Ok(files)
}
