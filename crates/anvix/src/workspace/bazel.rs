//! Read only the requested literal version record. Never execute downloaded
//! Starlark or expand arbitrary expressions, macros, or repository rules.
use super::*;
use archive::Archive;

const PYTHON: (&str, &str) = (
    "https://raw.githubusercontent.com/bazel-contrib/rules_python/1.6.3/python/versions.bzl",
    "5cdf62bd85da174da081d40ccdeabf436737011928b3562e9961930e9adc835f",
);
const YQ: (&str, &str) = (
    "https://raw.githubusercontent.com/aspect-build/bazel-lib/v2.22.5/lib/private/yq_toolchain.bzl",
    "8908e9895efa355bb588ce15ca799b47b83339d51e9f800007a87e1265c187db",
);

fn record(source: &str, table: &str, version: &str) -> Result<serde_json::Value> {
    let assignment = format!("{table} = {{");
    let mut lines = source
        .lines()
        .skip_while(|l| *l != assignment)
        .skip(1)
        .take_while(|l| !l.starts_with('}'));
    let start = format!("    \"{version}\": {{");
    lines
        .find(|l| *l == start)
        .with_context(|| format!("{table} has no release {version}"))?;
    let mut text = String::from("{");
    for line in lines {
        let s = line.trim();
        if s.starts_with('#') {
            continue;
        }
        if s.starts_with('}') && text.ends_with(',') {
            text.pop();
        }
        if line == "    }," {
            text.push('}');
            return serde_json::from_str(&text).context("unsupported Starlark version record");
        }
        text.push_str(s);
    }
    bail!("unterminated Starlark version record")
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub enum Rule {
    #[serde(rename = "rules_python")]
    Python,
    #[serde(rename = "bazel-lib/yq")]
    Yq,
}
impl Rule {
    pub fn tool(&self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Yq => "yq",
        }
    }
}

pub fn resolve(rule: &Rule, version: &str) -> Result<Archive> {
    let python = matches!(rule, Rule::Python);
    let (url, digest) = if python { PYTHON } else { YQ };
    let metadata = Archive {
        urls: vec![url.into()],
        sha256: Some(digest.into()),
        blake3: None,
        integrity: None,
        format: Some("binary".into()),
        executable: "metadata.bzl".into(),
    };
    let source = fs::read_to_string(metadata.download()?)?;
    let (arch, os) = (env::consts::ARCH, env::consts::OS);
    let mut result = Archive {
        urls: vec![],
        sha256: None,
        blake3: None,
        integrity: None,
        format: None,
        executable: String::new(),
    };
    if python {
        let entry = record(&source, "TOOL_VERSIONS", version)?;
        let suffix = match os {
            "linux" if cfg!(target_env = "musl") => "unknown-linux-musl",
            "linux" => "unknown-linux-gnu",
            "macos" => "apple-darwin",
            "windows" => "pc-windows-msvc",
            _ => bail!("unsupported rules_python host {os}"),
        };
        let host = format!("{arch}-{suffix}");
        result.sha256 = Some(
            entry["sha256"][&host]
                .as_str()
                .with_context(|| format!("missing Python {version} for {host}"))?
                .into(),
        );
        let template = entry["url"]
            .as_str()
            .context("unsupported Python URL template")?;
        let build = if os == "windows" && template < "20250317" {
            "shared-install_only"
        } else {
            "install_only"
        };
        let path = template
            .replace("{platform}", &host)
            .replace("{python_version}", version)
            .replace("{build}", build)
            .replace("{ext}", "tar.gz");
        ensure!(
            !path.contains('{') && path.ends_with(".tar.gz"),
            "unsupported Python artifact"
        );
        result.urls.push(format!(
            "https://github.com/astral-sh/python-build-standalone/releases/download/{path}"
        ));
        let prefix = entry["strip_prefix"]
            .as_str()
            .or_else(|| entry["strip_prefix"][&host].as_str())
            .unwrap_or("python");
        result.executable = if os == "windows" {
            format!("{prefix}/python.exe")
        } else {
            format!("{prefix}/bin/python3")
        };
    } else {
        let entry = record(&source, "YQ_VERSIONS", version)?;
        let cpu = match arch {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let kernel = if os == "macos" { "darwin" } else { os };
        let host = format!("{kernel}_{cpu}");
        result.integrity = Some(
            entry[&host]
                .as_str()
                .with_context(|| format!("missing yq {version} for {host}"))?
                .into(),
        );
        result.urls.push(format!(
            "https://github.com/mikefarah/yq/releases/download/v{version}/yq_{host}{}",
            env::consts::EXE_SUFFIX
        ));
        result.executable = format!("yq{}", env::consts::EXE_SUFFIX);
    }
    result.validate()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_literal_records_without_evaluating_starlark() {
        let source = r#"load("//lib:setup.bzl", "setup")
TABLE = {
    "1": {
        "url": "release/{platform}",
        "sha256": {
            "linux": "abc",
        },
    },
    "2": {
        "url": setup(),
    },
}
"#;
        assert_eq!(
            record(source, "TABLE", "1").unwrap()["sha256"]["linux"],
            "abc"
        );
        assert!(record(source, "TABLE", "2").is_err());
        assert!(record(source, "TABLE", "3").is_err());
    }
}
