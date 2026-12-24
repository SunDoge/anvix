//! On-disk ELF sizes. Section, input object and function totals are separate views.
use anyhow::{Context, Result, ensure};
use goblin::elf::{Elf, header, section_header as sh, sym};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

pub type Sizes = BTreeMap<String, u64>;
#[derive(Default, Serialize, Deserialize)]
pub struct Report {
    pub bytes: u64,
    pub attribution: String,
    pub sections: Sizes,
    pub crates: Sizes,
    pub functions: Sizes,
}

fn add(table: &mut Sizes, name: &str, bytes: u64) {
    *table.entry(name.to_owned()).or_default() += bytes;
}

fn demangle(name: &str) -> String {
    format!("{:#}", rustc_demangle::demangle(name))
}

fn owner(object: &str) -> Option<&str> {
    let file = object.rsplit('/').next()?;
    let stem = if let Some((lib, _)) = file.split_once(".rlib(") {
        lib.strip_prefix("lib")?
    } else if let Some((lib, _)) = file.split_once(".a(") {
        return Some(lib);
    } else if file.ends_with(".rcgu.o") {
        file.split('.').next()?
    } else {
        return None;
    };
    stem.split('-').next()
}

// LLD labels columns by indentation. Only count input sections, never also
// their output sections or symbol aliases. Exclude BSS and debug sections.
fn link_map(
    map: &str,
    sections: &BTreeMap<&str, bool>,
    functions: &mut BTreeMap<u64, (u64, String)>,
) -> Sizes {
    let mut lines = map.lines();
    let mut sizes = Sizes::new();
    let Some(header) = lines.next() else {
        return sizes;
    };
    let (Some(out), Some(input), Some(symbol)) =
        (header.find("Out"), header.find("In"), header.find("Symbol"))
    else {
        return sizes;
    };
    let mut executable = None;
    for line in lines {
        let Some(rest) = line.get(out..) else {
            continue;
        };
        let text = rest.trim_start();
        let col = line.len() - text.len();
        if col == out {
            executable = sections.get(text).copied();
            continue;
        }
        let Some(code) = executable else { continue };
        let mut cols = line.split_whitespace();
        let Some(addr) = cols.next().and_then(|v| u64::from_str_radix(v, 16).ok()) else {
            continue;
        };
        let Some(len) = cols.nth(1).and_then(|v| u64::from_str_radix(v, 16).ok()) else {
            continue;
        };
        if len == 0 {
            continue;
        }
        if col == input {
            if let Some((object, _)) = text.rsplit_once(":(")
                && let Some(name) = owner(object)
            {
                add(&mut sizes, name, len);
            }
        } else if col == symbol && code {
            functions
                .entry(addr)
                .or_insert_with(|| (len, demangle(text)));
        }
    }
    sizes
}

pub fn analyze(path: &Path, map: Option<&str>) -> Result<Report> {
    let bytes = fs::read(path)?;
    let elf = Elf::parse(&bytes).context("size inspection requires an ELF binary")?;
    ensure!(
        matches!(elf.header.e_type, header::ET_EXEC | header::ET_DYN),
        "expected an ELF executable or shared object"
    );
    let mut report = Report {
        bytes: bytes.len() as u64,
        ..Default::default()
    };
    let mut allocated = BTreeMap::new();
    for s in &elf.section_headers {
        if s.sh_type == sh::SHT_NOBITS || s.sh_type == sh::SHT_NULL {
            continue;
        }
        let name = elf.shdr_strtab.get_at(s.sh_name).unwrap_or("<unnamed>");
        ensure!(
            s.sh_offset
                .checked_add(s.sh_size)
                .is_some_and(|end| end <= report.bytes),
            "invalid ELF section range"
        );
        add(&mut report.sections, name, s.sh_size);
        if s.is_alloc() {
            allocated.insert(name, s.is_executable());
        }
    }
    let mut functions = BTreeMap::new();
    for (symbols, strings) in [(&elf.syms, &elf.strtab), (&elf.dynsyms, &elf.dynstrtab)] {
        for s in symbols.iter() {
            if s.st_type() != sym::STT_FUNC
                || s.st_size == 0
                || !elf
                    .section_headers
                    .get(s.st_shndx)
                    .is_some_and(|sec| sec.is_executable())
            {
                continue;
            }
            if let Some(name) = strings.get_at(s.st_name) {
                functions
                    .entry(s.st_value)
                    .or_insert_with(|| (s.st_size, demangle(name)));
            }
        }
    }
    if let Some(map) = map {
        report.crates = link_map(map, &allocated, &mut functions);
    }
    let mapped = !report.crates.is_empty();
    report.attribution = if mapped {
        "link-map"
    } else if functions.is_empty() {
        "none"
    } else {
        "symbols"
    }
    .into();
    for (_, (len, name)) in functions {
        if !mapped
            && let Some((prefix, _)) = name.trim_start_matches('<').split_once("::")
            && prefix.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !prefix.is_empty()
        {
            add(&mut report.crates, prefix, len);
        }
        add(&mut report.functions, &name, len);
    }
    Ok(report)
}

#[derive(Serialize)]
pub struct Chain {
    pub symbol: String,
    pub references: Vec<String>,
}
pub fn chains(diagnostics: &str) -> Vec<Chain> {
    let mut result = Vec::<Chain>::new();
    for line in diagnostics.lines() {
        let line = line.trim().trim_start_matches("linker stdout: ");
        if let Some(symbol) = line.strip_prefix("live symbol: ") {
            result.push(Chain {
                symbol: symbol.into(),
                references: vec![],
            });
        } else if let Some(reference) = line.strip_prefix(">>> referenced by: ")
            && let Some(chain) = result.last_mut()
        {
            chain.references.push(reference.into());
        }
    }
    result.retain(|chain| !chain.symbol.ends_with(" (no section)"));
    for chain in &mut result {
        chain.references.reverse();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_counts_inputs_once_and_ignores_non_file_sections() {
        let map = "             VMA              LMA     Size Align Out     In      Symbol
             100              100       20     1 .text
             100              100       20     1         /tmp/my dir/libdemo-abcd.rlib(a.o):(.text.f)
             100              100       20     1                 demo::f
             100              100       20     1                 alias
             120              120      100     1 .bss
             120              120      100     1         /tmp/libdemo-abcd.rlib(a.o):(.bss.x)";
        let mut functions = BTreeMap::new();
        let sizes = link_map(map, &BTreeMap::from([(".text", true)]), &mut functions);
        assert_eq!(sizes, Sizes::from([("demo".into(), 32)]));
        assert_eq!(functions, BTreeMap::from([(256, (32, "demo::f".into()))]));
    }

    #[test]
    fn lld_references_are_ordered_from_the_root() {
        let paths = chains(
            "linker stdout: live symbol: a:(leaf)\n>>> in live section: .text\n>>> referenced by: b:(parent)\n>>> referenced by: c:(root)\nlive symbol: foo (no section)\n",
        );
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].references, ["c:(root)", "b:(parent)"]);
        assert_eq!(paths[0].symbol, "a:(leaf)");
    }
}
