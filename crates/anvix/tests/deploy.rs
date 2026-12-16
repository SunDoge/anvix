#![cfg(target_os = "linux")]

use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::tempdir;

fn cli(dir: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .args(args)
        .env(
            "PATH",
            format!(
                "{}:{}",
                dir.join("tools").display(),
                env::var("PATH").unwrap()
            ),
        )
        .env("XDG_CONFIG_HOME", dir)
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{args:?}: {log}");
    log
}

fn fixture(d: &Path) {
    fs::create_dir(d.join("tools")).unwrap();
    for (name, script) in [
        (
            "systemctl",
            r#"#!/bin/bash
echo "$@" >> "$XDG_CONFIG_HOME/calls"
[[ $1 == --user ]] || exit 1
if [[ $2 == show ]]; then echo not-found; fi
if [[ $2 == restart ]]; then test -f "$XDG_CONFIG_HOME/systemd/user/$3"; fi
"#,
        ),
        (
            "curl",
            r#"#!/bin/bash
echo "$@" >> "$XDG_CONFIG_HOME/calls"
if [[ -e "$XDG_CONFIG_HOME/unhealthy" ]]; then echo 503; else echo 200; fi
"#,
        ),
        (
            "ssh",
            r#"#!/bin/bash
[[ $1 == -T && $4 == -- && $5 == deploy@demo && $# == 6 ]] || exit 1
echo ssh >> "$XDG_CONFIG_HOME/calls"
exec sh -c "$6"
"#,
        ),
    ] {
        let path = d.join("tools").join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(d.join("payload"), "version one").unwrap();
    fs::write(d.join("BUILD.ts"),format!(r#"import {{genRule}} from "anvix/core";
import {{deployment}} from "anvix/systemd";
const binary=genRule({{name:"binary",tool:"cp",srcs:["payload"],args:["{{src:0}}","{{out}}"],out:"app"}});
for (const name of ["api","worker"]) deployment({{
  name,scope:"user",binary,directory:`{}/${{name}}`,
  args:[name,"'not a shell'"],wantedBy:["default.target"],enable:true,
  healthCheck:{{port:9090,path:"/ready",attempts:1}},
}});"#,d.display())).unwrap();
}

#[test]
fn explicit_deployment_is_idempotent_and_restores_previous_releases() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fixture(d);
    let plan = cli(
        d,
        &["deploy", "--host", "deploy@demo", "--dry-run", ":all"],
        true,
    );
    assert!(
        plan.contains("api.service")
            && plan.contains("worker.service")
            && !d.join("calls").exists()
    );
    cli(d, &["build", "--no-daemon", ":api"], true);
    assert!(!d.join("api").exists() && !d.join("calls").exists());
    cli(d, &["deploy", "--host", "deploy@demo", ":all"], true);
    let current = d.join("api/current");
    let content = || fs::read_to_string(current.join("app")).unwrap();
    assert_eq!(content(), "version one");
    assert!(d.join("worker/current/app").is_file());
    assert!(
        fs::read_to_string(d.join("systemd/user/api.service"))
            .unwrap()
            .contains("/api/current/app")
    );
    let calls = || fs::read_to_string(d.join("calls")).unwrap();
    assert!(
        calls().contains("--user enable api.service")
            && calls().contains("http://127.0.0.1:9090/ready")
    );
    let deploy = ["deploy", "--local", ":api"];
    let first = fs::read_link(&current).unwrap();
    assert!(cli(d, &deploy, true).contains("unchanged"));
    assert_eq!(calls().matches("restart api.service").count(), 1);
    fs::write(d.join("payload"), "version two").unwrap();
    cli(d, &deploy, true);
    assert_eq!(content(), "version two");
    assert_eq!(fs::read_link(d.join("api/previous")).unwrap(), first);
    fs::write(d.join("unhealthy"), "").unwrap();
    fs::write(d.join("payload"), "version bad").unwrap();
    assert!(cli(d, &deploy, false).contains("health check failed"));
    assert_eq!(content(), "version two");
    fs::remove_file(d.join("unhealthy")).unwrap();
    fs::remove_file(d.join("payload")).unwrap();
    cli(d, &["deploy", "--local", "--rollback", ":api"], true);
    assert_eq!(content(), "version one");
    assert_eq!(fs::read_link(&current).unwrap(), first);
    fs::write(d.join("api/previous/app"), "corrupt").unwrap();
    assert!(
        cli(d, &["deploy", "--local", "--rollback", ":api"], false).contains("invalid release")
    );
    assert_eq!(fs::read_link(&current).unwrap(), first);
}

#[test]
fn deployment_rejects_ambiguous_targets_and_unmanaged_units() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fixture(d);
    for args in [
        &["deploy", ":api"][..],
        &["deploy", "--local"],
        &["deploy", "--local", ":binary"],
        &["deploy", "--host", "-options", ":api"],
        &[
            "deploy",
            "--local",
            "--target",
            "x86_64-pc-windows-gnu",
            ":api",
        ],
    ] {
        cli(d, args, false);
    }
    assert!(!d.join("calls").exists());
    fs::create_dir_all(d.join("systemd/user")).unwrap();
    let unit = d.join("systemd/user/api.service");
    fs::write(&unit, "existing").unwrap();
    assert!(cli(d, &["deploy", "--local", ":api"], false).contains("unmanaged unit"));
    assert_eq!(fs::read_to_string(&unit).unwrap(), "existing");
    fs::write(d.join("unhealthy"), "").unwrap();
    assert!(cli(d, &["deploy", "--local", ":worker"], false).contains("health check failed"));
    assert!(d.join("worker/current").symlink_metadata().is_err());
    assert!(
        d.join("systemd/user/worker.service")
            .symlink_metadata()
            .is_err()
    );
}

#[test]
fn lisette_service_planning_does_not_need_the_compiler_or_host() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = r#"import {lisette} from "anvix/lisette";
import {deployment} from "anvix/systemd";
const binary=lisette.binary({name:"backend",env:{CGO_ENABLED:"0"}});
deployment({name:"web",scope:"system",user:"demo",binary,directory:"/opt/demo",healthCheck:{port:8080}});"#;
    fs::write(d.join("BUILD.ts"), script).unwrap();
    let plan = cli(
        d,
        &[
            "deploy",
            "--host",
            "demo.invalid",
            "--dry-run",
            "--target",
            "aarch64-unknown-linux-gnu",
            ":web",
        ],
        true,
    );
    assert!(
        plan.contains("//:backend") && plan.contains("/opt/demo/current/app"),
        "{plan}"
    );
    fs::write(d.join("BUILD.ts"), script.replace("port:8080", "port:0")).unwrap();
    assert!(cli(d, &["check"], false).contains("health port"));
}

#[test]
fn release_assets_follow_rollback_and_controls_never_build() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fixture(d);
    fs::write(
        d.join("tools/journalctl"),
        "#!/bin/sh\necho \"$@\"\necho anvix:upload\n",
    )
    .unwrap();
    fs::set_permissions(
        d.join("tools/journalctl"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(d.join("config.toml"), "v1").unwrap();
    fs::create_dir(d.join("static")).unwrap();
    fs::write(d.join("static/index html"), "html").unwrap();
    let source=r#"import {genRule,glob} from "anvix/core";
import {credential,deployment} from "anvix/systemd";
const binary=genRule({name:"binary",tool:"cp",srcs:["payload"],args:["{src:0}","{out}"],out:"app"});
const data=genRule({name:"data",tool:"cp",srcs:["config.toml"],args:["{src:0}","{out}"],out:"copy"});
deployment({name:"api",binary,directory:"DIR/api",scope:"user",retain:2,
  credentials:{"token":"/etc/demo/secret"},args:["--token",credential("token")],
  files:{"config.toml":"config.toml","generated/copy":data,
    ...Object.fromEntries(glob(["static/**"]).map(file=>[file,file]))}
});"#.replace("DIR",d.to_str().unwrap());
    fs::write(d.join("BUILD.ts"), source).unwrap();
    let deploy = ["deploy", "--local", ":api"];
    cli(d, &deploy, true);
    let current = d.join("api/current");
    let read = |path: &str| fs::read_to_string(current.join(path)).unwrap();
    assert_eq!(read("static/index html"), "html");
    assert_eq!(read("generated/copy"), "v1");
    assert!(read("api.service").contains("LoadCredential=token:/etc/demo/secret"));
    assert!(read("api.service").contains("\"%d/token\""));
    let first = fs::read_link(&current).unwrap();
    for version in ["v2", "v3"] {
        fs::write(d.join("config.toml"), version).unwrap();
        cli(d, &deploy, true);
        assert_eq!(read("config.toml"), version);
        assert_eq!(read("generated/copy"), version);
    }
    assert!(!d.join("api").join(first).exists());
    assert_eq!(fs::read_dir(d.join("api/releases")).unwrap().count(), 2);
    fs::remove_file(d.join("payload")).unwrap();
    let history = cli(d, &["history", "--local", ":api"], true);
    assert!(
        history.contains("current releases/") && history.contains("previous releases/"),
        "{history}"
    );
    cli(d, &["rollback", "--local", ":api"], true);
    assert_eq!(read("config.toml"), "v2");
    assert_eq!(read("generated/copy"), "v2");
    for op in ["stop", "start", "restart", "status"] {
        cli(d, &[op, "--host", "deploy@demo", ":api"], true);
    }
    let calls = fs::read_to_string(d.join("calls")).unwrap();
    assert!(
        calls.contains("--user stop api.service")
            && calls.contains("--user start api.service")
            && calls.contains("ActiveState")
    );
    let logs = cli(d, &["logs", "--local", "-n", "42", "-f", ":api"], true);
    assert!(
        logs.contains("--lines 42 --user-unit api.service --follow")
            && logs.contains("anvix:upload"),
        "{logs}"
    );
}

#[test]
fn deployment_rejects_unsafe_release_files_and_missing_credentials() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fixture(d);
    let script = fs::read_to_string(d.join("BUILD.ts"))
        .unwrap()
        .replace("{deployment}", "{deployment,credential}");
    for (attr, expected) in [
        (r#"files:{"../bad":"payload"}"#, "relative path"),
        (r#"files:{"-":"payload"}"#, "reserved deployment path"),
        (r#"files:{"app":"payload"}"#, "reserved deployment path"),
        (
            r#"files:{"api.service":"payload"}"#,
            "reserved deployment path",
        ),
        (
            r#"files:{"data":"payload","data/a":"payload"}"#,
            "conflicting deployment path",
        ),
        ("retain:1", "retain must"),
        (
            r#"args:[credential("key")]"#,
            "undeclared systemd credential",
        ),
    ] {
        let body = script.replace("args:[name,\"'not a shell'\"]", attr);
        fs::write(d.join("BUILD.ts"), body).unwrap();
        let err = cli(d, &["check"], false);
        assert!(err.contains(expected), "{attr} {err}");
    }
}
