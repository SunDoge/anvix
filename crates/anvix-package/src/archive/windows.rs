//! Windows package constraints apply even on case-sensitive hosts.
use super::*;

pub(super) fn paths<'a>(names: impl IntoIterator<Item = &'a String>) -> Result<()> {
    let mut seen = BTreeMap::new();
    for name in names {
        let mut start = 0;
        for end in name.match_indices('/').map(|(i, _)| i).chain([name.len()]) {
            let part = &name[start..end];
            start = end + 1;
            let stem = part
                .split('.')
                .next()
                .unwrap()
                .trim_end()
                .to_ascii_uppercase();
            let device = matches!(
                stem.as_str(),
                "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            ) || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|s| {
                    matches!(
                        s,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
            ensure!(
                !device
                    && !part.ends_with([' ', '.'])
                    && !part.contains(['<', '>', '"', '|', '?', '*']),
                "invalid Windows package path: {name}"
            );
            let path = &name[..end];
            let file = end == name.len();
            if let Some((previous, was_file)) = seen.insert(path.to_lowercase(), (path, file)) {
                ensure!(
                    !file && !was_file && previous == path,
                    "conflicting Windows package paths: {previous} and {path}"
                );
            }
        }
    }
    Ok(())
}

pub(super) fn defines(values: &BTreeMap<String, String>) -> Result<()> {
    for (key, value) in values {
        ensure!(
            !key.is_empty()
                && !key.to_ascii_uppercase().starts_with("ANVIX_")
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && !value.contains(['\0', '\r', '\n']),
            "invalid or reserved NSIS define: {key}"
        );
    }
    Ok(())
}

pub(super) fn nsis(
    run: Run,
    files: &Files,
    exe: &Path,
    dest: &Path,
    arch: &str,
    script: &Path,
    defines: &BTreeMap<String, String>,
) -> Result<()> {
    let tmp = tempfile::tempdir_in(
        dest.parent()
            .context("missing installer output directory")?,
    )?;
    let root = tmp.path();
    stage(files, &root.join("payload"))?;
    fs::copy(script, root.join("installer.nsi"))
        .with_context(|| format!("staging NSIS script {}", script.display()))?;
    // Only switches depend on the host. Constant relative paths avoid embedding
    // workspace names or shell quoting in NSIS preprocessor definitions.
    let switch = if cfg!(windows) { "/" } else { "-" };
    let mut cmd = Command::new(exe);
    cmd.current_dir(root).stdout(std::io::stderr());
    for flag in [
        "V2",
        "NOCONFIG",
        "NOCD",
        "DANVIX_ROOT=payload",
        "DANVIX_OUT=installer.exe",
    ] {
        cmd.arg(format!("{switch}{flag}"));
    }
    cmd.arg(format!("{switch}DANVIX_ARCH={arch}"));
    for (key, value) in defines {
        cmd.arg(format!("{switch}D{key}={value}"));
    }
    run(cmd.arg("installer.nsi"))?;
    let output = root.join("installer.exe");
    ensure!(
        output.is_file(),
        "NSIS script must use OutFile \"${{ANVIX_OUT}}\""
    );
    fs::rename(output, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_rules_also_apply_on_unix_hosts() {
        for name in [
            "NUL",
            "bin/com1.txt",
            "bin/foo.",
            "test/aux .dll",
            "bad?name",
            "a/b ",
        ] {
            assert!(paths([&name.to_string()]).is_err(), "{name}");
        }
        for names in [
            ["bin/A.dll", "bin/a.DLL"],
            ["bin", "BIN/app.exe"],
            ["Lib/a", "lib/b"],
        ] {
            assert!(paths(names.map(String::from).iter()).is_err());
        }
        assert!(
            paths(
                ["bin/App Name.exe", "bin/com10.dll"]
                    .map(String::from)
                    .iter()
            )
            .is_ok()
        );
    }

    #[test]
    fn nsis_reserves_its_paths_and_checks_defines() {
        for key in ["ANVIX_OUT", "anvix_root", "A=B", "/X", ""] {
            assert!(defines(&BTreeMap::from([(key.into(), "test".into())])).is_err());
        }
    }
}
