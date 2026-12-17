//! Inspect target binaries without loading or executing them.
use anyhow::{Context as _, Result, bail, ensure};
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Debug, PartialEq)]
pub(super) struct Abi {
    os: &'static str,
    cpus: BTreeSet<u32>,
    is_64: bool,
    little_endian: bool,
}

impl Abi {
    pub(super) fn matches(&self, os: &str, executable: Option<&Self>) -> bool {
        self.os == os
            && executable
                .is_none_or(|app| app == self || (os == "macos" && app.cpus.is_subset(&self.cpus)))
    }
}

pub(super) struct Binary {
    pub(super) abi: Abi,
    pub(super) imports: Vec<String>,
    pub(super) paths: Vec<String>,
}

pub(super) fn glibc_limit(version: &str) -> Result<u16> {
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

pub(super) fn read(path: &Path, limit: Option<u16>) -> Result<Binary> {
    use goblin::{Object, mach::Mach};
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let (abi, imports, paths) =
        match Object::parse(&bytes).with_context(|| format!("parse {}", path.display()))? {
            Object::Elf(e) => {
                if let Some(limit) = limit {
                    check_glibc(&e, limit, path)?;
                }
                (
                    Abi {
                        os: "linux",
                        cpus: [e.header.e_machine.into()].into(),
                        is_64: e.is_64,
                        little_endian: e.little_endian,
                    },
                    e.libraries,
                    [e.rpaths, e.runpaths].concat(),
                )
            }
            Object::PE(p) => (
                Abi {
                    os: "windows",
                    cpus: [p.header.coff_header.machine.into()].into(),
                    is_64: p.is_64,
                    little_endian: true,
                },
                p.libraries,
                vec![],
            ),
            Object::Mach(Mach::Binary(m)) => (
                Abi {
                    os: "macos",
                    cpus: [m.header.cputype].into(),
                    is_64: m.is_64,
                    little_endian: m.little_endian,
                },
                m.libs.into_iter().skip(1).collect(),
                m.rpaths,
            ),
            Object::Mach(Mach::Fat(fat)) => {
                let mut cpus = BTreeSet::new();
                let mut imports = BTreeSet::new();
                let mut paths = BTreeSet::new();
                for member in &fat {
                    let goblin::mach::SingleArch::MachO(m) = member? else {
                        bail!("expected Mach-O slice")
                    };
                    ensure!(
                        m.is_64 && m.little_endian && cpus.insert(m.header.cputype),
                        "invalid universal Mach-O"
                    );
                    imports.extend(m.libs.into_iter().skip(1));
                    paths.extend(m.rpaths);
                }
                ensure!(!cpus.is_empty(), "empty universal Mach-O");
                (
                    Abi {
                        os: "macos",
                        cpus,
                        is_64: true,
                        little_endian: true,
                    },
                    imports.into_iter().collect(),
                    paths.into_iter().collect(),
                )
            }
            _ => bail!("expected an ELF, PE or Mach-O binary: {}", path.display()),
        };
    Ok(Binary {
        abi,
        imports: imports.into_iter().map(String::from).collect(),
        paths: paths.into_iter().map(String::from).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn universal_library_must_cover_every_executable_slice() {
        let mac = |cpus: &[u32]| Abi {
            os: "macos",
            cpus: cpus.iter().copied().collect(),
            is_64: true,
            little_endian: true,
        };
        let thin = mac(&[1]);
        let universal = mac(&[1, 2]);
        assert!(universal.matches("macos", Some(&thin)));
        assert!(!thin.matches("macos", Some(&universal)));
        assert!(!thin.matches("macos", Some(&mac(&[2]))));
        assert!(!universal.matches("linux", None));
    }
}
