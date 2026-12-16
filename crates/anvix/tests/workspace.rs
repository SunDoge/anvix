//! No network or system package manager is required by these fixtures.
#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use tempfile::tempdir;

fn cli(dir: &Path, args: &[&str], success: bool) -> String {
    let path = std::env::join_paths([dir.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .env("PATH", path)
        .env("ROOT", dir)
        .env_remove("ANVIX_CACHE_URL")
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.success(), success, "{args:?}: {text}");
    text
}

fn tool(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn strict_workspace_precedes_provider_and_target_execution() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
genRule({name:"ok",tool:"touch",args:["ran","{out}"],out:"x"});"#,
    )
    .unwrap();
    tool(d, "bin/mise", "touch provider; exit 1");
    let file = d.join("WORKSPACE.ts");
    for (body, expected) in [
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name: 1});",
            "TS2322",
        ),
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name:'x'}); bun.toolchain({version:1});",
            "TS2322",
        ),
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name:'x'}); workspace({name:'y'});",
            "duplicate workspace",
        ),
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name:'x', members:['../site']});",
            "invalid label",
        ),
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name:'x'}); for (let i=0;i<2;i++) bun.toolchain({version:'1.4.5'});",
            "duplicate toolchain",
        ),
        (
            "import { workspace } from 'anvix/workspace';\nworkspace({name:'x'}); bun.toolchain({version:'latest'});",
            "TS2322",
        ),
    ] {
        fs::write(&file, format!("import {{bun}} from 'anvix/bun'; {body}")).unwrap();
        let log = cli(d, &["build", ":ok"], false);
        assert!(log.contains(expected), "{log}");
    }
    assert!(!d.join("ran").exists());
    fs::write(
        file,
        "import { workspace } from 'anvix/workspace';\nimport {bun} from 'anvix/bun'; workspace({name:'x'}); bun.toolchain({version:'1.4.5'});",
    )
    .unwrap();
    cli(d, &["build", ":ok"], true);
    assert!(d.join("ran").exists() && !d.join("provider").exists());
    cli(d, &["tsconfig"], true);
    assert!(
        fs::read_to_string(d.join("tsconfig.json"))
            .unwrap()
            .contains("WORKSPACE.ts")
    );
    #[cfg(target_os = "linux")]
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn managed_bun_is_lazy_locked_and_invalidated_in_the_daemon() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let site = d.join("site");
    fs::create_dir(&site).unwrap();
    let pin = |version: &str| {
        fs::write(
            d.join("WORKSPACE.ts"),
            format!(
                r#"import {{ workspace }} from "anvix/workspace";

        workspace({{ name: "demo", members: ["site"] }});
        import {{bun}} from "anvix/bun";
        bun.toolchain({{version:"{version}"}});
    "#
            ),
        )
        .unwrap()
    };
    pin("1.2.3");
    fs::write(
        site.join("package.json"),
        r#"{"name":"site","scripts":{"check":"check","build":"build"}}"#,
    )
    .unwrap();
    fs::write(
        site.join("BUILD.ts"),
        r#"
        import {bun} from "anvix/bun";
        const site = bun.project();
        const check = site.task("check", {inputs:["input"]});
        site.task("build", {deps:[check], inputs:["input"], outputs:["dist/**"]});
    "#,
    )
    .unwrap();
    fs::write(site.join("input"), "test").unwrap();
    tool(d, "bin/bun", "echo wrong-bun; exit 9");
    tool(
        d,
        "bin/mise",
        r#"
echo "$*" >> "$ROOT/calls"
case "$1" in
  which) test "$2 $3" = "bun --tool"; test -f "$ROOT/$4/ready"; echo "$ROOT/$4/bun";;
  install) touch "$ROOT/$2/ready";;
  *) exit 2;;
esac"#,
    );
    for version in ["1.2.3", "1.2.4"] {
        tool(
            d,
            &format!("bun@{version}/bun"),
            r#"
version=$(basename "$(dirname "$0")")
version=${version#bun@}
if test "$1" = --version; then echo "$version"; exit; fi
test "$PWD" = "$ROOT/site"
test "$(command -v bun)" = "$0"
if test "$1" = install; then
    test "$2" = --frozen-lockfile
    test "$(cat bun.lock)" != fail
    mkdir -p node_modules; cp bun.lock node_modules/installed; exit
fi
test "$1 $2" = "--bun run"
echo "$3" >> "$ROOT/tasks"
if test "$3" = build; then
    mkdir -p dist
    echo "$version $(cat node_modules/installed)" > dist/result
fi"#,
        );
    }
    assert!(cli(d, &["query"], true).contains("//site:build"));
    assert!(cli(d, &["plan", "//site:build"], true).contains("1.2.3"));
    assert!(!d.join("calls").exists());
    assert!(cli(d, &["build", "//site:build"], false).contains("bun.lock"));
    let lock = site.join("bun.lock");
    fs::write(&lock, "a").unwrap();
    let build = || {
        cli(d, &["build", "//site:build"], true);
        fs::read_to_string(site.join("dist/result")).unwrap()
    };
    assert_eq!(build(), "1.2.3 a\n");
    fs::remove_dir_all(site.join("node_modules")).unwrap();
    assert_eq!(build(), "1.2.3 a\n");
    assert!(site.join("node_modules/installed").is_file());
    assert_eq!(
        fs::read_to_string(d.join("tasks")).unwrap(),
        "check\nbuild\n"
    );
    fs::write(&lock, "b").unwrap();
    assert_eq!(build(), "1.2.3 b\n");
    pin("1.2.4");
    assert_eq!(build(), "1.2.4 b\n");
    let calls = fs::read_to_string(d.join("calls")).unwrap();
    assert_eq!(calls.matches("install bun@").count(), 2);
    fs::write(&lock, "fail").unwrap();
    assert!(cli(d, &["build", "//site:build"], false).contains("bun install"));
    assert_eq!(
        fs::read_to_string(d.join("tasks")).unwrap().lines().count(),
        6
    );
    #[cfg(target_os = "linux")]
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn rustup_provisions_the_requested_tools_without_changing_defaults() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("WORKSPACE.ts"),
        "import { workspace } from 'anvix/workspace';\nimport {rust} from 'anvix/rust'; workspace({name:'demo'}); rust.toolchain({version:'1.90.0'});",
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'compiler',tool:'rustc',args:['--version']});",
    )
    .unwrap();
    tool(
        d,
        "bin/rustup",
        r#"
case "$*" in
    'which --toolchain 1.90.0 cargo') test -e "$ROOT/installed"; echo "$ROOT/rust/bin/cargo";;
    'toolchain install 1.90.0 --profile minimal') touch "$ROOT/installed";;
    *) exit 2;;
esac"#,
    );
    tool(d, "rust/bin/cargo", "exit 2");
    tool(
        d,
        "rust/bin/rustc",
        r#"test "$RUSTUP_TOOLCHAIN" = "1.90.0"; test "$(command -v cargo)" = "$ROOT/rust/bin/cargo"; echo selected-rustc"#,
    );
    assert!(cli(d, &["run", "--no-daemon", ":compiler"], true).contains("selected-rustc"));
}

#[test]
fn embedded_modules_enforce_provider_types_and_dates() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'demo',tool:'echo',args:[]});",
    )
    .unwrap();
    let imports = r#"import { workspace } from "anvix/workspace";

import {rust} from "anvix/rust";
import {bun} from "anvix/bun";
import {go} from "anvix/go";
import {rustup} from "anvix/rustup";
import {archive} from "anvix/providers/archive";
import {mise} from "anvix/mise";
import {system} from "anvix/system";
import {bazel} from "anvix/providers/bazel";
import {s3} from "anvix/cache/s3";
import {reapi} from "anvix/cache/reapi";
import {zstd} from "anvix/compression/zstd";
workspace({name:"types"});
"#;
    for (code, error) in [
        (
            "rust.toolchain({channel:'stable',date:'2025-03-01'});",
            "TS",
        ),
        (
            "rust.toolchain({version:'1.80.0',provider:rustup({components:['invalid']})});",
            "TS",
        ),
        (
            "rust.toolchain({channel:'nightly',date:'2026-02-29'});",
            "invalid Rust toolchain date",
        ),
        (
            "toolchain({name:'bun',provider:'mise',version:'1.4.5'});",
            "TS2304",
        ),
        ("import {toolchain} from 'anvix/toolchain';", "TS2305"),
        ("bun.toolchain({version:'1.4.5',provider:'mise'});", "TS"),
        (
            "const conf={version:'1.80.0',components:['clippy']} as const; rust.toolchain(conf);",
            "TS",
        ),
        (
            "rust.toolchain({channel:'nightly',targets:['aarch64-unknown-linux-gnu']});",
            "TS",
        ),
        (
            "const conf={profile:'minimal',path:'/bin'} as const; rustup(conf);",
            "TS",
        ),
        (
            "const conf={package:'bun',components:['clippy']}; mise(conf);",
            "TS",
        ),
        ("system({path:'relative'});", "TS"),
        ("system().toolchain({name:'rust',version:'1.80.0'});", "TS"),
        ("bun.toolchain({version:'canary',provider:system()});", "TS"),
        (
            "bun.toolchain({version:'1.4.5',provider:bazel.pythonStandalone()});",
            "TS",
        ),
        ("go.toolchain({version:'1.24',provider:system()});", "TS"),
        (
            "archive({urls:['https://example.org/tool'],sha256:'a',blake3:'b',executable:'tool'});",
            "TS",
        ),
        ("bun.toolchain({version:'1.4'});", "TS"),
        ("go.toolchain({version:'1.24',provider:rustup()});", "TS"),
        (
            "archive({urls:['https://example.org/tool'],executable:'tool'});",
            "TS",
        ),
        ("zstd({level:10});", "TS"),
        (
            "const opts={bucket:'demo',url:'https://example.org'}; s3(opts);",
            "TS",
        ),
        ("reapi({url:'https://example.org'});", "TS"),
        (
            "import { cache } from 'anvix/workspace';\ncache({remote:{url:'grpc://example.org',level:2}});",
            "TS",
        ),
        ("import { bad } from 'anvix/unknown';", "TS2307"),
    ] {
        fs::write(d.join("WORKSPACE.ts"), format!("{imports}{code}")).unwrap();
        let msg = cli(d, &["check"], false);
        assert!(msg.contains(error), "{code}: {msg}");
    }
    fs::write(d.join("WORKSPACE.ts"),format!("import {{ cache }} from 'anvix/workspace';\n{imports}cache({{remote:reapi({{url:'grpc://example.org',compression:zstd()}})}}); rust.toolchain({{version:'1.80.0',provider:rustup({{profile:'default'}})}}); go.toolchain({{version:'1.24'}});")).unwrap();
    cli(d, &["check"], true);
}

#[test]
fn system_provider_checks_versions_and_locks_executable_bytes() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let ws = d.join("WORKSPACE.ts");
    let set_version = |v: &str| {
        fs::write(
            &ws,
            format!(
                r#"import {{ workspace }} from "anvix/workspace";

import {{system}} from "anvix/system";
workspace({{name:"local"}});
system().toolchain({{name:"demo",version:"{v}"}});
"#
            ),
        )
        .unwrap()
    };
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'demo',tool:'demo',args:['run']});",
    )
    .unwrap();
    let args = ["run", "--no-daemon", ":demo"];
    tool(d, "bin/demo", "echo demo 1.2.3");
    set_version("1.2.4");
    assert!(cli(d, &args, false).contains("expected demo@1.2.4"));
    set_version("1.2.3");
    assert!(cli(d, &args, true).contains("demo 1.2.3"));
    let lock = fs::read(d.join("anvix.lock")).unwrap();
    tool(d, "bin/demo", "echo demo 1.2.3 # replacement");
    assert!(cli(d, &args, false).contains("differs from anvix.lock"));
    assert_eq!(fs::read(d.join("anvix.lock")).unwrap(), lock);
}

#[test]
fn archive_mirrors_checksum_and_offline_recovery() {
    use sha2::{Digest, Sha256};
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let data = b"#!/bin/sh\necho verified\n";
    fs::write(d.join("tool"), data).unwrap();
    fs::write(d.join("bad"), "bad").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'demo',tool:'demo',args:[]});",
    )
    .unwrap();
    let declare = |algorithm: &str, digest: &str, exe: &str| {
        fs::write(d.join("WORKSPACE.ts"),format!(r#"import {{ workspace }} from "anvix/workspace";

import {{archive}} from "anvix/providers/archive";
workspace({{name:"archives"}});
const pkg=archive({{urls:["file://{0}/bad","file://{0}/tool"],executable:"{exe}",{algorithm}:"{digest}"}});
pkg.toolchain({{name:"demo",version:"1"}});
"#,d.display())).unwrap();
    };
    let args = ["run", "--no-daemon", ":demo"];
    declare("sha256", &"0".repeat(64), "../escape");
    assert!(cli(d, &args, false).contains("project-relative"));
    declare("sha256", &"0".repeat(64), "bin/demo");
    assert!(cli(d, &args, false).contains("checksum mismatch"));
    declare("sha256", &hex::encode(Sha256::digest(data)), "bin/demo");
    assert!(cli(d, &args, true).contains("verified"));
    declare("blake3", &blake3::hash(data).to_string(), "bin/demo");
    assert!(cli(d, &args, true).contains("verified"));
    fs::remove_file(d.join("tool")).unwrap();
    fs::remove_dir_all(d.join(".anvix/cache")).unwrap();
    assert!(cli(d, &args, true).contains("verified"));
}

#[test]
#[ignore = "downloads pinned rules_python and bazel-lib artifacts from GitHub"]
fn bazel_binary_providers() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("WORKSPACE.ts"),
        r#"import { workspace } from "anvix/workspace";

import {python} from "anvix/python";
import {yq} from "anvix/yq";
import {bazel} from "anvix/providers/bazel";
workspace({name:"bazel"});
python.toolchain({version:"3.13.2",provider:bazel.pythonStandalone()});
yq.toolchain({version:"4.45.2",provider:bazel.yq()});
"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { commandRun } from "anvix/core";

commandRun({name:"yq",tool:"yq",args:["--version"]});
commandRun({name:"python",tool:"python3",args:["-c","import ssl, sys; print(sys.version)"]});
"#,
    )
    .unwrap();
    for (target, version) in [(":yq", "4.45.2"), (":python", "3.13.2")] {
        for offline in ["0", "1"] {
            let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
                .current_dir(d)
                .env("ANVIX_OFFLINE", offline)
                .env("PATH", "/missing")
                .args(["run", "--no-daemon", target])
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains(version),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn rustup_adds_only_missing_components_and_targets() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("WORKSPACE.ts"),
        r#"import { workspace } from "anvix/workspace";

import {rust} from "anvix/rust";
import {rustup} from "anvix/rustup";
workspace({name:"demo"});
rust.toolchain({channel:"nightly",date:"2026-10-15",provider:rustup({
  profile:"default",components:["rustfmt","clippy"],targets:["aarch64-unknown-linux-gnu"]
})});
"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'compiler',tool:'rustc',args:[]});",
    )
    .unwrap();
    tool(
        d,
        "bin/rustup",
        r#"
case "$*" in
    'which --toolchain nightly-2026-10-15 cargo') test -e "$ROOT/installed"; echo "$ROOT/rust/bin/cargo";;
    'toolchain install nightly-2026-10-15 --profile default') touch "$ROOT/installed";;
    'component list --toolchain nightly-2026-10-15 --installed') echo rustfmt-x86_64-unknown-linux-gnu;;
    'target list --toolchain nightly-2026-10-15 --installed') echo x86_64-unknown-linux-gnu;;
    'component add --toolchain nightly-2026-10-15 clippy') touch "$ROOT/clippy";;
    'target add --toolchain nightly-2026-10-15 aarch64-unknown-linux-gnu') touch "$ROOT/target-ready";;
    *) exit 2;;
esac"#,
    );
    tool(d, "rust/bin/cargo", "exit 2");
    tool(
        d,
        "rust/bin/rustc",
        r#"test -e "$ROOT/clippy"; test -e "$ROOT/target-ready""#,
    );
    cli(d, &["run", "--no-daemon", ":compiler"], true);
}

#[test]
fn plan_keeps_each_providers_options_scoped() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("WORKSPACE.ts"),r#"import { workspace } from "anvix/workspace";

import {bun} from "anvix/bun";
import {rust} from "anvix/rust";
import {rustup, type RustupOptions} from "anvix/rustup";
import {mise} from "anvix/mise";
import {system} from "anvix/system";
import {yq} from "anvix/yq";
workspace({name:"providers"});
const options = {profile:"minimal",components:["clippy"],targets:["aarch64-unknown-linux-gnu"]} satisfies RustupOptions;
rust.toolchain({channel:"nightly",date:"2026-10-15",provider:rustup(options)});
bun.toolchain({version:"1.4.5",provider:mise({package:"bun"})});
system({path:"/usr/bin/protoc"}).toolchain({name:"protoc",version:"30.2"});
yq.toolchain({version:"4.45.2"});
"#).unwrap();
    fs::write(
        d.join("BUILD.ts"),
        "import { commandRun } from 'anvix/core';\ncommandRun({name:'demo',tool:'echo',args:[]});",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["plan", ":demo"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let graph: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        graph["workspace"]["toolchains"],
        serde_json::json!({
            "rust":{"version":"nightly-2026-10-15","provider":{"kind":"rustup","profile":"minimal","components":["clippy"],"targets":["aarch64-unknown-linux-gnu"]}},
            "bun":{"version":"1.4.5","provider":{"kind":"mise","package":"bun"}},
            "protoc":{"version":"30.2","provider":{"kind":"system","path":"/usr/bin/protoc"}},
            "yq":{"version":"4.45.2","provider":{"kind":"bazel","rule":"bazel-lib/yq"}}
        })
    );
    assert!(!d.join("anvix.lock").exists());
}

#[test]
fn git_sources_are_pinned_lazy_and_repatch_offline() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let repo = d.join("upstream");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=Test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(repo.join("value"), "base\n").unwrap();
    git(&["add", "value"]);
    git(&["commit", "-qm", "first"]);
    let sha = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("value"), "newer\n").unwrap();
    git(&["commit", "-qam", "second"]);
    let declare = |commit: &str, patches: &str| {
        fs::write(
            d.join("WORKSPACE.ts"),
            format!(
                r#"import {{ workspace }} from "anvix/workspace";

import {{git}} from "anvix/git";
workspace({{name:"fixture"}});
git.repository({{name:"dep",url:"file://{}",commit:"{commit}",patches:{patches}}});
"#,
                repo.display()
            ),
        )
        .unwrap();
    };
    fs::create_dir(d.join("pkg")).unwrap();
    fs::write(
        d.join("pkg/BUILD.ts"),
        r#"import { genRule } from "anvix/core";

import {external} from "anvix/external";
genRule({name:"copy",srcs:[external("dep").path("value")],tool:"cp",args:["{src:0}","{out}"],out:"copy"});
"#,
    )
    .unwrap();
    declare("main", "[]");
    assert!(cli(d, &["fetch"], false).contains("40-digit"));
    declare(&sha, "[1]");
    assert!(cli(d, &["fetch"], false).contains("TS2322"));
    declare(&sha, "[]");
    cli(d, &["check", "//pkg:copy"], true);
    assert!(!d.join(".anvix/external").exists());
    let build = || {
        let log = cli(d, &["build", "--no-daemon", "//pkg:copy"], true);
        fs::read_to_string(
            log.lines()
                .next()
                .unwrap()
                .strip_prefix("//pkg:copy ")
                .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(build(), "base\n");
    std::os::unix::fs::symlink("value", repo.join("link")).unwrap();
    git(&["add", "link"]);
    git(&["commit", "-qm", "link"]);
    declare(&git(&["rev-parse", "HEAD"]), "[]");
    assert!(cli(d, &["fetch"], false).contains("unsupported Git link"));
    fs::remove_dir_all(&repo).unwrap();
    let patch = |file: &str, before: &str, after: &str| {
        fs::write(d.join(file), format!("diff --git a/value b/value\n--- a/value\n+++ b/value\n@@ -1 +1 @@\n-{before}\n+{after}\n")).unwrap();
    };
    patch("a.patch", "base", "one");
    patch("b.patch", "one", "two");
    declare(&sha, r#"["a.patch","b.patch"]"#);
    cli(d, &["fetch", "dep"], true);
    assert_eq!(build(), "two\n");
    patch("b.patch", "one", "three");
    assert_eq!(build(), "three\n");
    declare(&sha, r#"["b.patch","a.patch"]"#);
    assert!(cli(d, &["fetch"], false).contains("applying b.patch"));
    cli(d, &["clean"], true);
    declare(&sha, r#"["a.patch","b.patch"]"#);
    assert_eq!(build(), "three\n");
}

#[test]
fn external_archive_verifies_mirrors_strips_patches_and_globs() {
    use sha2::{Digest, Sha256};
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let mut tar = tar::Builder::new(Vec::new());
    let mut pax = tar::Header::new_gnu();
    pax.set_entry_type(tar::EntryType::new(b'g'));
    let comment = b"16 comment=demo\n";
    pax.set_size(comment.len() as u64);
    tar.append_data(&mut pax, "pax_global_header", &comment[..])
        .unwrap();
    for name in [
        "lib/src/value.txt",
        "lib/src/skip.txt",
        "lib/src/BUILD.ts",
        "other/value.txt",
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, &b"base\n"[..]).unwrap();
    }
    let bytes = tar.into_inner().unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    let upstream = d.join("lib.tar");
    fs::write(&upstream, bytes).unwrap();
    fs::write(d.join("bad.tar"), "wrong").unwrap();
    fs::write(
        d.join("fix.patch"),
        "--- a/src/value.txt\n+++ b/src/value.txt\n@@ -1 +1 @@\n-base\n+patched\n",
    )
    .unwrap();
    let declare = |prefix: &str, checksum: &str| {
        fs::write(
            d.join("WORKSPACE.ts"),
            format!(
                r#"import {{ workspace }} from "anvix/workspace";

import {{http}} from "anvix/http";
workspace({{name:"demo"}});
http.archive({{
  name: "lib", urls: ["file://{0}/bad.tar","file://{0}/lib.tar"],
  sha256: "{checksum}", stripPrefix: "{prefix}", patches: ["fix.patch"],
}});
"#,
                d.display()
            ),
        )
        .unwrap();
    };
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

import {external} from "anvix/external";
const lib = external("lib");
const files = lib.glob(["**/*.txt"], ["src/skip.txt"]);
if (files.length !== 1 || files[0] !== lib.path("src/value.txt")) throw Error("bad glob");
genRule({name:"copy",srcs:files,tool:"cp",args:["{src:0}","{out}"],out:"copy"});
"#,
    )
    .unwrap();
    declare("../escape", &digest);
    assert!(cli(d, &["fetch"], false).contains("project-relative"));
    declare("lib", &"0".repeat(64));
    assert!(cli(d, &["fetch"], false).contains("checksum mismatch"));
    declare("missing", &digest);
    assert!(cli(d, &["fetch"], false).contains("missing stripPrefix"));
    declare("lib", &digest);
    fs::remove_file(upstream).unwrap();
    let output = cli(d, &["build", "--no-daemon", ":copy"], true);
    let path = output
        .lines()
        .next()
        .unwrap()
        .strip_prefix("//:copy ")
        .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "patched\n");
    assert!(!d.join("src").exists());
}

#[test]
fn pinned_go_ignores_host_goroot_for_lisette() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("WORKSPACE.ts"),
        r#"import {workspace} from "anvix/workspace";
import {go} from "anvix/go";
import {system} from "anvix/system";
workspace({name:"demo"});
go.toolchain({version:"1.26.7", provider:system()});"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {check} from "anvix/lisette";
check({name:"verify"});"#,
    )
    .unwrap();
    fs::write(d.join("lisette.toml"), "").unwrap();
    tool(d, "bin/lis", "go version");
    tool(
        d,
        "bin/go",
        r#"test -z "${GOROOT:-}"
test "$GOTOOLCHAIN" = local
echo go version go1.26.7"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .env("PATH", d.join("bin"))
        .env("GOROOT", "/wrong/go")
        .env_remove("ANVIX_CACHE_URL")
        .args(["test", ":verify"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn imported_scripts_preserve_arguments_order_and_cache_inputs() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    tool(d, "bin/bun", r#"echo "$*" >> "$ROOT/runner""#);
    tool(
        d,
        "node_modules/.bin/record",
        r#"
printf '[%s]' "$@" >> log
test "$1" != fail
mkdir -p dist
echo "$1" >dist/result"#,
    );
    let build = r#"import {jsWorkspace} from "anvix/workspace";
import {toolBuild} from "anvix/core";
const ws=jsWorkspace({manager:"bun"});
const prepare=toolBuild({name:"prepare",tool:"sh",args:["-c","echo prep >> steps"]});
ws.task("build-crypto",{script:"build:crypto",parse:true,inputs:["package.json"],outputs:["dist/**"],after:[prepare]});
ws.task("original",{script:"build:crypto",cache:false});
ws.service("preview",{script:"serve:crypto"});
"#;
    fs::write(d.join("BUILD.ts"), build).unwrap();
    let manifest = |nested: &str| {
        fs::write(
            d.join("package.json"),
            serde_json::json!({"scripts":{
                "build:crypto":r#"bun run i18n&&record "A && B" 'x y' "" && record end"#,
                "serve:crypto":"vite dev",
                "i18n":"bun run 'locale:gen'",
                "locale:gen":nested,
            }})
            .to_string(),
        )
        .unwrap();
    };
    manifest("record first");
    let plan = cli(d, &["plan", ":build-crypto"], true);
    assert!(plan.contains("A && B") && plan.contains("first"), "{plan}");
    assert!(!d.join("steps").exists() && !d.join("log").exists() && !d.join("runner").exists());
    let build = |ok| cli(d, &["build", ":build-crypto"], ok);
    build(true);
    fs::remove_file(d.join("dist/result")).unwrap();
    build(true);
    assert_eq!(fs::read_to_string(d.join("steps")).unwrap(), "prep\nprep\n");
    assert_eq!(fs::read_to_string(d.join("dist/result")).unwrap(), "end\n");
    let log = || fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(log(), "[first][A && B][x y][][end]");
    manifest("record changed");
    build(true);
    assert!(log().ends_with("[changed][A && B][x y][][end]"));
    manifest("record fail");
    build(false);
    assert!(log().ends_with("[fail]"));
    cli(d, &["build", ":original"], true);
    assert_eq!(
        fs::read_to_string(d.join("runner")).unwrap(),
        "run build:crypto\n"
    );
    cli(d, &["run", ":preview", "--", "--port", "4321"], true);
    assert!(
        fs::read_to_string(d.join("runner"))
            .unwrap()
            .ends_with("run serve:crypto --port 4321\n")
    );
    for (nested, expected) in [
        ("bun run build:crypto", "script cycle"),
        ("bun run unknown", "missing package.json script unknown"),
        ("record prefix | cat", "unsupported shell syntax"),
        ("record $HOME", "unsupported shell expansion"),
        ("record 'abc", "unterminated quote"),
        ("record ok &&", "empty command"),
    ] {
        manifest(nested);
        let diag = cli(d, &["plan", ":build-crypto"], false);
        assert!(diag.contains(expected), "{diag}");
    }
    fs::write(
        d.join("package.json"),
        r#"{"scripts":{"serve:crypto":"vite dev"}}"#,
    )
    .unwrap();
    assert!(cli(d, &["check"], false).contains("missing package.json script build:crypto"));
    #[cfg(target_os = "linux")]
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn output_free_steps_gate_commands_without_taking_artifact_slots() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let body = r#"import {toolBuild,genRule,commandRun} from "anvix/core";
const i18n=toolBuild({name:"i18n",tool:"sh",args:["-c","echo i18n >> log; test ! -e fail"]});
const check=toolBuild({name:"check",tool:"sh",args:["-c","echo check >> log"],after:[i18n]});
const file=genRule({name:"data",tool:"touch",args:["{out}"],out:"data"});
commandRun({name:"app",tool:"sh",args:["-c",'test -f "$1" && echo app >> log',"app","{dep:0}"],deps:[file],after:[check]});"#;
    fs::write(d.join("BUILD.ts"), body).unwrap();
    cli(d, &["run", ":app"], true);
    fs::write(d.join("fail"), "").unwrap();
    cli(d, &["run", ":app"], false);
    assert_eq!(
        fs::read_to_string(d.join("log")).unwrap(),
        "i18n\ncheck\napp\ni18n\n"
    );
    fs::write(
        d.join("BUILD.ts"),
        body.replace("name:\"i18n\"", "name:\"i18n\",after:[\":check\"]"),
    )
    .unwrap();
    assert!(cli(d, &["plan", ":app"], false).contains("cycle"));
    #[cfg(target_os = "linux")]
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn docker_buildx_load_and_export_are_distinct() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    tool(
        d,
        "bin/docker",
        r#"
printf '%s\n' "$@" >> "$ROOT/log"
test "$1" = buildx && test "$2" = build
while [ "$#" -gt 0 ]; do
  case "$1" in
    --file) shift; grep -q 'FROM scratch' "$1" ;;
    --build-context) shift; test -f "${1#app=}/hello" ;;
    --output) shift; printf '%s' "${1%,dest=*}" > "${1#*,dest=}" ;;
  esac
  shift
done"#,
    );
    fs::create_dir(d.join("image")).unwrap();
    fs::write(d.join("BUILD.ts"), r#"import { docker } from "anvix/docker";
import { genRule, toolBuild } from "anvix/core";
const hello = genRule({name:"hello", tool:"anvix:write-file", args:["hello"], out:"hello"});
const dockerfile = docker.file({name:"recipe", content:"FROM scratch\nCOPY --from=app /hello /hello\n"});
const config = { tag:"demo:test", context:"image", dockerfile, contexts:{app:{directoryOf:hello}},
  buildArgs:{GREETING:"hello world; $(touch injected)"}, labels:{"org.example":"demo"}, target:"final", platform:"linux/amd64" } as const;
const image = docker.build({...config,name:"image",pull:true,noCache:true});
toolBuild({name:"verify",after:[image],tool:"test",args:["-s","log"]});
docker.archive({...config,name:"export",out:"demo.tar",format:"docker"});
docker.archive({...config,name:"oci",out:"oci.tar",format:"oci",builder:"remote"});"#).unwrap();
    cli(d, &["check"], true);
    assert!(!d.join("log").exists());
    for _ in 0..2 {
        cli(d, &["build", ":verify"], true);
    }
    let log = fs::read_to_string(d.join("log")).unwrap();
    assert_eq!(log.matches("--load\n").count(), 2);
    assert!(log.contains("--tag\ndemo:test\n--target\nfinal\n--platform\nlinux/amd64\n"));
    assert!(log.contains("--pull\n--no-cache\n--build-arg\nGREETING=hello world; $(touch injected)\n--label\norg.example=demo\n"));
    assert!(log.ends_with("\nimage\n"));
    assert!(!d.join("injected").exists());
    cli(
        d,
        &[
            "package",
            "--out-dir",
            "release",
            "--checksums",
            "sha256,blake3",
        ],
        true,
    );
    for (file, format) in [("demo", "docker"), ("oci", "oci")] {
        let path = format!("release/{file}.tar");
        assert_eq!(
            fs::read_to_string(d.join(&path)).unwrap(),
            format!("type={format}")
        );
        for ext in ["sha256", "blake3"] {
            assert!(d.join(format!("{path}.{ext}")).is_file());
        }
    }
    assert_eq!(
        fs::read_to_string(d.join("log"))
            .unwrap()
            .matches("--load\n")
            .count(),
        2
    );
}

#[test]
fn docker_rejects_invalid_output_modes_before_execution() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for rule in [
        r#"docker.build({name:"x",tag:"demo",out:"demo.tar"})"#,
        r#"docker.archive({name:"x",tag:"demo",format:"registry",out:"demo.tar"})"#,
    ] {
        fs::write(
            d.join("BUILD.ts"),
            format!(r#"import {{docker}} from "anvix/docker"; {rule};"#),
        )
        .unwrap();
        assert!(cli(d, &["check"], false).contains("TS"));
    }
}

#[test]
fn docker_save_builds_the_local_image_before_packaging() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    tool(
        d,
        "bin/docker",
        r#"
case "$1" in
  buildx)
    test "$*" = "buildx build --load --tag demo:local --file image/Customfile image"
    touch loaded ;;
  image)
    test -f loaded
    test "$2" = save && test "$3" = --output && test "$5" = demo:local
    echo demo > "$4" ;;
  *) exit 1 ;;
esac"#,
    );
    fs::create_dir(d.join("image")).unwrap();
    fs::write(d.join("image/Customfile"), "FROM scratch\n").unwrap();
    fs::write(d.join("BUILD.ts"),r#"import {docker} from "anvix/docker";
const image = docker.build({name:"image",tag:"demo:local",context:"image",dockerfile:"image/Customfile"});
docker.save({name:"tar",image,out:"image.tar"});"#).unwrap();
    cli(d, &["package", ":tar"], true);
    assert_eq!(
        fs::read_to_string(d.join("dist/image.tar")).unwrap(),
        "demo\n"
    );
    assert!(d.join("dist/image.tar.sha256").is_file());
}

#[test]
fn unsafe_bash_declares_commands_and_returns_artifacts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.ts"),r#"import {unsafe} from "anvix/unsafe";
import {toolBuild} from "anvix/core";
const output = unsafe(({bash}) => {
  const prepare = bash.build({name:"prepare", script:"echo ran >> count"});
  const generated = bash.generate({name:"generated",file:"make file.sh",out:"hello world",
    args:["hello $(touch injected)"]});
  bash.run({name:"show",script:'printf "%s" "$1"',args:["hello world"]});
  bash.test({name:"fails",script:"false | true"});
  return bash.build({name:"copy",after:[prepare],args:[generated],out:"copy.txt",package:true,
    env:{profile:"literal"},script:'cat "$1" > "$ANVIX_OUT"\necho "${profile} {out} {src:0}" >> "$ANVIX_OUT"'});
});
toolBuild({name:"read",tool:"cp",args:[output,"result"]});"#).unwrap();
    let file = d.join("make file.sh");
    fs::write(&file, "echo generated >> log\necho \"$1\" > \"$ANVIX_OUT\"").unwrap();
    cli(d, &["check"], true);
    cli(d, &["plan", ":read"], true);
    assert!(!d.join("count").exists() && !d.join("log").exists());
    assert!(cli(d, &["run", ":show"], true).contains("hello world"));
    cli(d, &["test", ":fails"], false);
    cli(d, &["build", ":read"], true);
    cli(d, &["package", ":copy"], true);
    for path in ["result", "dist/copy.txt"] {
        assert_eq!(
            fs::read_to_string(d.join(path)).unwrap(),
            "hello $(touch injected)\nliteral {out} {src:0}\n"
        );
    }
    assert!(!d.join("injected").exists());
    assert_eq!(fs::read_to_string(d.join("count")).unwrap(), "ran\nran\n");
    assert_eq!(fs::read_to_string(d.join("log")).unwrap(), "generated\n");
    fs::write(&file, "echo changed > \"$ANVIX_OUT\"").unwrap();
    cli(d, &["build", ":read"], true);
    assert!(
        fs::read_to_string(d.join("result"))
            .unwrap()
            .starts_with("changed\n")
    );
}

#[test]
fn unsafe_bash_rejects_invalid_and_escaped_declarations() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for (body, error) in [
        (
            r#"unsafe(({bash}) => bash.run({name:"x",script:"true",file:"x.sh"}))"#,
            "TS",
        ),
        (
            r#"unsafe(({bash}) => bash.build({name:"x",script:"true",package:true}))"#,
            "TS",
        ),
        (
            r#"unsafe(({bash}) => bash).run({name:"x",script:"true"})"#,
            "inside unsafe()",
        ),
    ] {
        fs::write(
            d.join("BUILD.ts"),
            format!(r#"import {{unsafe}} from "anvix/unsafe"; {body};"#),
        )
        .unwrap();
        assert!(cli(d, &["check"], false).contains(error));
    }
}
