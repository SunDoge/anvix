use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn invoke(dir: &Path, args: &[&str], input: &str, ok: bool) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .env_remove("ANVIX_FRONTEND")
        .env_remove("ANVIX_CACHE_URL")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.success(), ok, "{args:?}: {err}");
    if ok {
        String::from_utf8(out.stdout).unwrap()
    } else {
        err.into_owned()
    }
}
const TYLE: &str = r#"import "anvix/core";
import "anvix/host";
struct Release { version: str }
struct Options { release: Release }
pub fn build(ctx:core::BuildContext) -> Vec<core::Rule> {
 let version=match json::decode(Options,host::input_json()) {
 .Ok(cfg) => cfg.release.version, .Err(_) => "absent",
 };
 [core::write_file("version","version",version).rule]
}"#;
const DATA: &str = r#"{"release":{"version":"0.1.6"}}"#;

#[test]
fn input_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("project")).unwrap();
    fs::write(d.join("project/BUILD.tyl"), TYLE).unwrap();
    fs::write(d.join("config.json"), DATA).unwrap();
    for source in [DATA, "@config.json", "-"] {
        let plan = invoke(
            d,
            &["plan", "project", ":version", "--input", source],
            DATA,
            true,
        );
        let json: serde_json::Value = serde_json::from_str(&plan).unwrap();
        assert_eq!(json["nodes"]["//:version"]["args"][0], "0.1.6");
    }
    for source in ["@missing", "@", "[]", "null", "{", "1", "{} {}"] {
        assert!(invoke(d, &["plan", "project", "--input", source], "", false).contains("--input"));
    }
    fs::write(d.join("large"), vec![b' '; (1 << 20) + 1]).unwrap();
    assert!(invoke(d, &["plan", "project", "--input", "@large"], "", false).contains("1 MiB"));
}
#[test]
fn ts_input() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.ts"),r#"import { inputJson } from "anvix/json";
import { genRule } from "anvix/core";
const version = inputJson((data) => {
  if (typeof data !== "object" || !data || !("version" in data) || typeof data.version !== "string") throw new Error("expected version");
  return data.version;
});
genRule({name:"demo",tool:"echo",args:[version],out:"example"});"#).unwrap();
    let plan = invoke(
        d,
        &["plan", ":demo", "--input", r#"{"version":"0.1.6"}"#],
        "",
        true,
    );
    assert!(plan.contains("0.1.6"));
    assert!(invoke(d, &["plan", ":demo"], "", false).contains("expected version"));
}

#[cfg(target_os = "linux")]
#[test]
fn daemon_keeps_input_scoped() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.tyl"), TYLE).unwrap();
    let read = |args: &[&str]| {
        let out = invoke(d, args, "", true);
        fs::read_to_string(out.split_whitespace().last().unwrap()).unwrap()
    };
    for v in ["0.1.6", "0.1.7", "0.1.6"] {
        fs::write(d.join("params.json"), DATA.replace("0.1.6", v)).unwrap();
        assert_eq!(
            read(&["build", ":version", "--daemon", "--input", "@params.json"]),
            v
        );
    }
    assert_eq!(read(&["build", ":version", "--daemon"]), "absent");
    invoke(d, &["daemon", "stop"], "", true);
}

#[cfg(unix)]
#[test]
fn package_from_agent_stdin() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {inputJson} from "anvix/json";
import {genRule} from "anvix/core";
const value = inputJson();
genRule({name:"release",package:true,tool:"sh",out:"payload.json",
  args:["-c", "printf '%s' \"$1\" > \"$2\"", "sh", JSON.stringify(value), "{out}"]});"#,
    )
    .unwrap();
    for json in [
        r#"{"version":"1.2.3","targets":["mac","linux"],"features":{"strip":true}}"#,
        r#"{"version":"1.2.4","targets":[],"previous":null}"#,
    ] {
        invoke(d, &["package", ":release", "--input", "-"], json, true);
        let actual: serde_json::Value =
            serde_json::from_slice(&fs::read(d.join("dist/payload.json")).unwrap()).unwrap();
        assert_eq!(
            actual,
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
    }
}
