//! Read target imports as data. Only declared SDKs can supply runtime libraries.
use crate::Run;
use anvix_platform as platform;
use anvix_platform::files::safe;
use anyhow::{Context as _, Result, bail, ensure};
use platform::patterns::Patterns;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const TOOL: &str = "anvix:app";

#[derive(Deserialize)]
struct Group {
    id: String,
    directory: String,
    patterns: Vec<String>,
    required: bool,
}
#[derive(Deserialize)]
struct Policy {
    os: String,
    executable: String,
    groups: Vec<Group>,
    system: Vec<String>,
    exclude: Vec<String>,
    strict: bool,
    pinned: bool,
    #[serde(rename = "maxGlibc")]
    max_glibc: Option<String>,
}

fn parse(args: &[String]) -> Result<Policy> {
    let [spec] = args else {
        bail!("expected one app specification")
    };
    Ok(serde_json::from_str(spec)?)
}
fn filename(name: &str) -> Result<()> {
    safe(name)?;
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "invalid runtime filename {name:?}"
    );
    Ok(())
}
pub fn validate(args: &[String], out: &str, count: usize) -> Result<()> {
    ensure!(out == "app/.ready", "invalid app output");
    validated(args, count).map(|_| ())
}

fn validated(args: &[String], count: usize) -> Result<Policy> {
    let p = parse(args)?;
    if let Some(version) = &p.max_glibc {
        ensure!(p.os == "linux", "maxGlibc requires Linux");
        glibc_limit(version)?;
    }
    ensure!(
        count == 1 + p.groups.len() + usize::from(p.pinned),
        "invalid app output or dependencies"
    );
    ensure!(
        matches!(p.os.as_str(), "linux" | "macos" | "windows"),
        "unsupported app platform"
    );
    filename(&p.executable)?;
    for g in &p.groups {
        ensure!(
            !g.patterns.is_empty() && !g.id.is_empty(),
            "empty library group {}",
            g.id
        );
        if g.directory != "." {
            safe(&g.directory)?;
            ensure!(!g.directory.contains(['\\', ':']), "invalid SDK directory");
        }
    }
    for pattern in p
        .groups
        .iter()
        .flat_map(|g| &g.patterns)
        .chain(&p.system)
        .chain(&p.exclude)
    {
        filename(pattern)?;
        platform::patterns::validate(pattern)?;
    }
    Ok(p)
}

pub fn required_tool(args: &[String]) -> Result<Option<&'static str>> {
    let p = parse(args)?;
    Ok(if p.pinned || p.groups.is_empty() || p.os == "windows" {
        None
    } else if p.os == "linux" {
        Some("patchelf")
    } else {
        Some("install_name_tool")
    })
}

#[derive(Debug, PartialEq)]
struct Abi(&'static str, u32, bool, bool);
struct Binary {
    abi: Abi,
    imports: Vec<String>,
    paths: Vec<String>,
}
fn glibc_limit(version: &str) -> Result<u16> {
    version
        .strip_prefix("2.")
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|minor| version == format!("2.{minor}"))
        .with_context(|| format!("invalid maxGlibc {version}, expected 2.MINOR"))
}

// Inspect version *requirements*, not definitions exported by the library.
fn check_glibc(elf: &goblin::elf::Elf<'_>, limit: u16, path: &Path) -> Result<()> {
    use goblin::elf::symver::VER_FLG_WEAK;
    let mut count = 0;
    for need in elf.verneed.iter().flat_map(|section| section.iter()) {
        count += 1;
        let mut entries = 0;
        for aux in need.iter() {
            entries += 1;
            if aux.vna_flags & VER_FLG_WEAK != 0 {
                continue;
            }
            let name = elf
                .dynstrtab
                .get_at(aux.vna_name)
                .context("invalid ELF version name")?;
            let Some(version) = name.strip_prefix("GLIBC_") else {
                continue;
            };
            let required = match version {
                "ABI_DT_RELR" => (36, 0),
                _ => {
                    let v = version.strip_prefix("2.").with_context(|| {
                        format!("{}: unsupported requirement {name}", path.display())
                    })?;
                    let (minor, patch) = v.split_once('.').unwrap_or((v, "0"));
                    (minor.parse::<u16>()?, patch.parse::<u16>()?)
                }
            };
            ensure!(
                required <= (limit, 0),
                "{} requires {name}, exceeds maxGlibc 2.{limit}",
                path.display()
            );
        }
        ensure!(
            entries == need.vn_cnt,
            "incomplete ELF version requirements in {}",
            path.display()
        );
    }
    if let Some(dynamic) = &elf.dynamic {
        ensure!(
            count == dynamic.info.verneednum,
            "missing ELF version requirements in {}",
            path.display()
        );
    }
    Ok(())
}

fn read(path: &Path, limit: Option<u16>) -> Result<Binary> {
    use goblin::{Object, mach::Mach};
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let (abi, imports, paths) =
        match Object::parse(&bytes).with_context(|| format!("parse {}", path.display()))? {
            Object::Elf(e) => {
                if let Some(limit) = limit {
                    check_glibc(&e, limit, path)?;
                }
                (
                    Abi("linux", e.header.e_machine.into(), e.is_64, e.little_endian),
                    e.libraries,
                    [e.rpaths, e.runpaths].concat(),
                )
            }
            Object::PE(p) => (
                Abi(
                    "windows",
                    p.header.coff_header.machine.into(),
                    p.is_64,
                    true,
                ),
                p.libraries,
                vec![],
            ),
            Object::Mach(Mach::Binary(m)) => (
                Abi("macos", m.header.cputype, m.is_64, m.little_endian),
                m.libs.into_iter().skip(1).collect(),
                m.rpaths,
            ),
            _ => bail!(
                "expected an ELF, PE or single-architecture Mach-O binary: {}",
                path.display()
            ),
        };
    Ok(Binary {
        abi,
        imports: imports.into_iter().map(String::from).collect(),
        paths: paths.into_iter().map(String::from).collect(),
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub required_by: BTreeSet<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Report {
    pub binary: String,
    pub libraries: Vec<Library>,
}

struct Classifier {
    system: Patterns,
    exclude: Patterns,
    groups: Vec<Patterns>,
    strict: bool,
}

impl Classifier {
    fn new(p: &Policy) -> Result<Self> {
        let compile = |patterns: &[String]| Patterns::names(patterns, p.os != "windows");
        Ok(Self {
            system: compile(&p.system)?,
            exclude: compile(&p.exclude)?,
            groups: p
                .groups
                .iter()
                .map(|g| compile(&g.patterns))
                .collect::<Result<_>>()?,
            strict: p.strict,
        })
    }
    fn classify(&self, name: &str) -> Result<(&'static str, Option<usize>)> {
        let path = Path::new(name);
        let mut choices = Vec::new();
        if self.system.matches(path) {
            choices.push(("system", None));
        }
        if self.exclude.matches(path) {
            choices.push(("excluded", None));
        }
        for (i, g) in self.groups.iter().enumerate() {
            if g.matches(path) {
                choices.push(("bundled", Some(i)));
            }
        }
        ensure!(
            choices.len() <= 1,
            "conflicting library policies for {name}"
        );
        ensure!(
            !choices.is_empty() || !self.strict,
            "unclassified library {name}"
        );
        Ok(choices.pop().unwrap_or(("unclassified", None)))
    }
}
impl Policy {
    fn normalize(&self, name: &str) -> String {
        if self.os == "windows" {
            name.to_ascii_lowercase()
        } else {
            name.to_owned()
        }
    }
}

fn copy(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest.parent().unwrap())?;
    ensure!(
        !dest.exists(),
        "duplicate runtime destination {}",
        dest.display()
    );
    fs::copy(src, dest)?;
    platform::set_mode(&fs::File::open(dest)?, 0o755)?;
    Ok(())
}
fn sdk_file(marker: &Path, dir: &str, name: &str, windows: bool) -> Result<PathBuf> {
    let root = marker
        .parent()
        .context("missing SDK root")?
        .canonicalize()?;
    let directory = root.join(dir).canonicalize()?;
    ensure!(directory.starts_with(&root), "SDK directory escapes root");
    let mut file = directory.join(name);
    if windows && !file.exists() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
            {
                ensure!(!file.exists(), "ambiguous DLL {name}");
                file = path;
            }
        }
    }
    let file = file.canonicalize()?;
    ensure!(
        file.starts_with(root) && file.is_file(),
        "invalid SDK library {name}"
    );
    Ok(file)
}
pub fn build(run: Run, args: &[String], deps: &[PathBuf], tool: &Path, dest: &Path) -> Result<()> {
    let p = validated(args, deps.len())?;
    let limit = p.max_glibc.as_deref().map(glibc_limit).transpose()?;
    let classifier = Classifier::new(&p)?;
    let root = dest.parent().context("missing app output directory")?;
    let windows = p.os == "windows";
    let mac = p.os == "macos";
    let (binary, lib) = match p.os.as_str() {
        "linux" => (format!("bin/{}", p.executable), "lib"),
        "macos" => (format!("MacOS/{}", p.executable), "Frameworks"),
        _ if p.executable.to_ascii_lowercase().ends_with(".exe") => (p.executable.clone(), ""),
        _ => (format!("{}.exe", p.executable), ""),
    };
    let patch = if p.pinned { deps.last().unwrap() } else { tool };
    copy(&deps[0], &root.join(&binary))?;
    let mut queue = VecDeque::from([binary.clone()]);
    let mut libs = BTreeMap::<String, Library>::new();
    let mut abi = None;
    while let Some(relative) = queue.pop_front() {
        let main = relative == binary;
        let path = root.join(&relative);
        let object = read(&path, limit)?;
        ensure!(
            object.abi.0 == p.os && abi.as_ref().is_none_or(|a| a == &object.abi),
            "incompatible binary {relative}"
        );
        abi = Some(object.abi);
        let mut changes = Vec::new();
        for import in &object.imports {
            let name = if mac {
                import.rsplit('/').next().unwrap()
            } else {
                import
            };
            filename(name)?;
            let key = p.normalize(name);
            if !libs.contains_key(&key) {
                let (kind, index) = classifier
                    .classify(name)
                    .with_context(|| format!("required by {relative}"))?;
                let mut item = Library {
                    name: name.into(),
                    kind: kind.into(),
                    sdk: None,
                    source: None,
                    required_by: Default::default(),
                };
                if let Some(i) = index {
                    let g = &p.groups[i];
                    let src =
                        sdk_file(&deps[i + 1], &g.directory, name, windows).with_context(|| {
                            format!("{}: missing or invalid {name} required by {relative}", g.id)
                        })?;
                    let target = if windows {
                        name.into()
                    } else {
                        format!("{lib}/{name}")
                    };
                    copy(&src, &root.join(&target))?;
                    queue.push_back(target);
                    item.sdk = Some(g.id.clone());
                    item.source = Some(format!("{}/{name}", g.directory));
                }
                libs.insert(key.clone(), item);
            }
            let item = libs.get_mut(&key).unwrap();
            item.required_by.insert(relative.clone());
            if mac && item.sdk.is_some() {
                let prefix = if main {
                    "@executable_path/../Frameworks"
                } else {
                    "@loader_path"
                };
                changes.push((import, format!("{prefix}/{name}")));
            }
        }
        if mac && (!main || !changes.is_empty()) {
            let mut cmd = Command::new(patch);
            if !main {
                cmd.arg("-id").arg(format!(
                    "@rpath/{}",
                    relative.strip_prefix("Frameworks/").unwrap()
                ));
            }
            for (from, to) in &changes {
                cmd.arg("-change").arg(from).arg(to);
            }
            run(cmd.arg(&path))?;
            let staged = read(&path, limit)?;
            ensure!(
                changes.iter().all(|(_, to)| staged.imports.contains(to)),
                "invalid install names in {relative}"
            );
        } else if p.os == "linux" && (!p.groups.is_empty() || p.pinned) {
            let rpath = if main { "$ORIGIN/../lib" } else { "$ORIGIN" };
            run(Command::new(patch).args(["--set-rpath", rpath]).arg(&path))?;
            let staged = read(&path, limit)?;
            ensure!(
                staged.paths == [rpath] && staged.imports == object.imports,
                "invalid relocated ELF {relative}"
            );
        }
    }
    for group in p.groups.iter().filter(|g| g.required) {
        for pattern in &group.patterns {
            let matcher = Patterns::names(&[p.normalize(pattern)], true)?;
            ensure!(
                libs.iter()
                    .any(|(name, item)| item.sdk.as_ref() == Some(&group.id)
                        && matcher.matches(Path::new(name))),
                "{}: missing required import {pattern}",
                group.id
            );
        }
    }
    let report = Report {
        binary,
        libraries: libs.into_values().collect(),
    };
    fs::write(
        root.join("libraries.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    fs::write(dest, [])?;
    Ok(())
}

/// Read the staged report or inspect direct imports in a standalone binary.
pub fn inspect(path: &Path, staged: bool) -> Result<Report> {
    let report = if staged {
        serde_json::from_slice(&fs::read(path.with_file_name("libraries.json"))?)?
    } else {
        let binary = path.file_name().unwrap().to_string_lossy().into_owned();
        let libraries = read(path, None)?
            .imports
            .into_iter()
            .map(|name| Library {
                name,
                kind: "unclassified".into(),
                sdk: None,
                source: None,
                required_by: BTreeSet::from([binary.clone()]),
            })
            .collect();
        Report { binary, libraries }
    };
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_relocation_tools_without_executing_target_code() {
        for (os, pinned, expected) in [
            ("linux", false, Some("patchelf")),
            ("linux", true, None),
            ("macos", false, Some("install_name_tool")),
            ("windows", false, None),
        ] {
            let args = [serde_json::json!({
                "os":os, "executable":"demo","pinned":pinned,
                "groups":[{"id":"media","directory":"lib","patterns":["codec.*"],"required":true}],
                "system":[],"exclude":[],"strict":true
            })
            .to_string()];
            validate(&args, "app/.ready", 2 + usize::from(pinned)).unwrap();
            assert_eq!(required_tool(&args).unwrap(), expected);
            assert!(validate(&args, "app/.ready", 1).is_err());
        }
    }
}
