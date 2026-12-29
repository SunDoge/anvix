use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn run(root: &Path, args: &[&str], success: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(root)
        .args(args)
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.success(), success, "{args:?}: {stderr}");
    if success {
        String::from_utf8(out.stdout).unwrap()
    } else {
        stderr.into_owned()
    }
}

fn write(root: &Path, name: &str, body: &str) {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, body).unwrap();
}

#[test]
fn visibility_guards_every_edge_including_public_aliases() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "lib/BUILD.ts",
        r#"import { alias, packageDefaults, fileGroup } from "anvix/core";

packageDefaults({visibility:["//visibility:private"]});
const hidden = fileGroup({name:"hidden",srcs:["data"]});
alias({name:"api",actual:hidden,visibility:["//apps:__subpackages__"]});
alias({name:"exact",actual:hidden,visibility:["//apps:__pkg__"]});
alias({name:"open",actual:hidden,visibility:["//visibility:public"]});
"#,
    );
    for pkg in ["apps", "apps/player", "apps2"] {
        write(
            d,
            &format!("{pkg}/BUILD.ts"),
            r#"import { alias, fileGroup, genRule } from "anvix/core";
import { library as ccLibrary } from "anvix/cc";

fileGroup({name:"allowed",srcs:["//lib:api"]});
alias({name:"direct",actual:"//lib:hidden"});
alias({name:"pkg",actual:"//lib:exact"});
alias({name:"public",actual:"//lib:open"});
ccLibrary({name:"bad",srcs:["file.c"],hdrs:["//lib:hidden"]});
genRule({name:"leak",deps:["//lib:hidden"],tool:"cp",args:[],out:"out"});
"#,
        );
    }
    for target in [
        "//lib:hidden",
        "//apps:allowed",
        "//apps/player:allowed",
        "//apps:pkg",
        "//apps2:public",
    ] {
        run(d, &["check", target], true);
    }
    for target in [
        "//apps2:allowed",
        "//apps/player:pkg",
        "//apps:direct",
        "//apps:bad",
        "//apps:leak",
    ] {
        let err = run(d, &["check", target], false);
        assert!(err.contains("not visible") && err.contains(target), "{err}");
    }
    assert_eq!(
        run(
            d,
            &["query", "somepath(//apps/player:allowed, //lib:hidden)"],
            true
        ),
        "//apps/player:allowed\n//lib:api\n//lib:hidden\n"
    );
}

#[test]
fn select_uses_target_specificity_and_host_tools() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import { alias, genRule } from "anvix/core";
import { configSetting, select } from "anvix/config";

const arm = configSetting({name:"arm",values:{arch:"aarch64",cross:true}});
const darwin = configSetting({name:"darwin",values:{os:"macos",arch:"aarch64",cross:true}});
const debug = configSetting({name:"debug",values:{profile:"debug"}});
const flag = select({[arm]:"arm",[darwin]:"darwin","//conditions:default":"native"});
const tool = genRule({name:"generator",tool:"cp",srcs:[flag],args:["{src:0}","{out}"],out:"tool"});
const host = alias({name:"host",actual:tool});
genRule({name:"app",tool:host,args:[flag,select({[debug]:"dbg","//conditions:default":"opt"}),"{out}"],out:"out"});
"#,
    );
    let plan =
        |args: &[&str]| -> serde_json::Value { serde_json::from_str(&run(d, args, true)).unwrap() };
    let graph = plan(&[
        "plan",
        "--target",
        "aarch64-apple-darwin",
        "--debug",
        ":app",
    ]);
    let nodes = &graph["nodes"];
    assert_eq!(nodes["//:app"]["args"][0], "darwin");
    assert_eq!(nodes["//:app"]["args"][1], "dbg");
    assert_eq!(nodes["//:generator[host]"]["srcs"][0], "native");
    assert_eq!(nodes["//:host[host]"]["deps"][0], "//:generator[host]");
    let graph = plan(&["plan", "--target", "aarch64-unknown-linux-gnu", ":app"]);
    assert_eq!(graph["nodes"]["//:app"]["args"][0], "arm");
    assert_eq!(graph["nodes"]["//:app"]["args"][1], "opt");
    assert_eq!(
        run(d, &["query", "--kind", "config_setting"], true),
        "//:arm\n//:darwin\n//:debug\n"
    );
    assert!(run(d, &["build", "--no-daemon", ":debug"], false).contains("not a build target"));
}

#[test]
fn invalid_rules_are_diagnosed_before_execution() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for (script, reason) in [
        (
            r#"import { alias, fileGroup } from "anvix/core";
alias({name:"a",actual:":b"}); fileGroup({name:"b",srcs:[":a"]});"#,
            "dependency cycle",
        ),
        (
            r#"import { fileGroup } from "anvix/core";
fileGroup({name:"a",srcs:["../escape"]});"#,
            "project-relative",
        ),
        (
            r#"import { alias } from "anvix/core";
alias({name:"a",actual:":missing"});"#,
            "unknown target",
        ),
        (
            r#"import { fileGroup } from "anvix/core";
fileGroup({name:"a",srcs:[],visibility:["//visibility:private","//:__pkg__"]});"#,
            "stand alone",
        ),
        (
            r#"import { fileGroup } from "anvix/core";
fileGroup({name:"a",srcs:[],visibility:["//lib:__bad__"]});"#,
            "TS2322",
        ),
        (
            r#"import { configSetting } from "anvix/config";
configSetting({name:"debug",values:{profile:"fast"}});"#,
            "TS2322",
        ),
        (
            r#"import { configSetting, select } from "anvix/config";
configSetting({name:"a",values:{cross:true}}); select({":a":"x"});"#,
            "no matching",
        ),
        (
            r#"import { select } from "anvix/config";
select({":missing":"bad","//conditions:default":"ok"});"#,
            "unknown configSetting",
        ),
        (
            r#"import { configSetting, select } from "anvix/config";
const a=configSetting({name:"a",values:{cross:false}});
            const b=configSetting({name:"b",values:{zig:false}});
            select({[a]:"one",[b]:"two"});"#,
            "ambiguous select",
        ),
        (
            r#"import { fileGroup } from "anvix/core";
import { configSetting, select } from "anvix/config";
const a=configSetting({name:"a",values:{cross:false}});
            fileGroup({name:"group",srcs:select({[a]:["ok"],"//conditions:default":[42]})});"#,
            "TS2322",
        ),
    ] {
        write(d, "BUILD.ts", script);
        let err = run(d, &["check"], false);
        assert!(err.contains(reason), "{script}: {err}");
    }
}

#[cfg(unix)]
#[test]
fn nested_groups_forward_generated_inputs_and_invalidate_in_daemon() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "assets/first file", "A");
    write(d, "assets/last", "B");
    write(
        d,
        "assets/BUILD.ts",
        r#"import { alias, fileGroup, glob, genRule } from "anvix/core";

const initial = fileGroup({name:"initial",srcs:glob(["first*"])});
const generated = genRule({name:"generated",srcs:["last"],tool:"cp",args:["{src:0}","{out}"],out:"result"});
const both = fileGroup({name:"both",srcs:[initial,generated,initial]});
alias({name:"api",actual:both});
"#,
    );
    write(
        d,
        "app/BUILD.ts",
        r#"import { alias, fileGroup, commandTest, genRule } from "anvix/core";
import { configSetting, select } from "anvix/config";

const debug = configSetting({name:"debug",values:{profile:"debug"}});
const data = fileGroup({name:"data",srcs:select({[debug]:["//assets:initial"],"//conditions:default":["//assets:api"]})});
const concat = genRule({name:"concat",tool:"sh",srcs:[data],args:["-c",'cat "$@" > "{out}"',"sh","{srcs}"],out:"data.txt"});
alias({name:"export",actual:concat});
commandTest({name:"verify",tool:"test",args:["-f","BUILD.ts"]});
"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import { alias, commandRun } from "anvix/core";

alias({name:"result",actual:"//app:export"});
alias({name:"test",actual:"//app:verify"});
commandRun({name:"echo",srcs:["//assets:api"],tool:"cat",args:["{src:1}","{src:0}"]});
"#,
    );
    let build = |profile: &str, target: &str| {
        let output = run(d, &["build", profile, target], true);
        let path = output.trim().split_once(' ').unwrap().1;
        (path.to_owned(), fs::read_to_string(path).unwrap())
    };
    let first = build("--release", ":result");
    assert_eq!(first.1, "AB");
    assert_eq!(first, build("--release", "//app:concat"));
    assert_eq!(build("--debug", ":result").1, "A");
    assert_eq!(run(d, &["run", ":echo"], true), "BA");
    let manifest: serde_json::Value =
        serde_json::from_str(&build("--release", "//assets:api").1).unwrap();
    assert_eq!(manifest[0], "first file");
    assert_eq!(manifest.as_array().unwrap().len(), 2);
    write(d, "assets/last", "C");
    assert_eq!(build("--release", ":result").1, "AC");
    write(d, "assets/first file", "D");
    assert_eq!(build("--release", ":result").1, "DC");
    write(d, "assets/first2", "E");
    assert_eq!(build("--release", ":result").1, "DEC");
    assert!(run(d, &["test", ":test"], true).contains("PASS //app:verify"));
    #[cfg(target_os = "linux")]
    run(d, &["daemon", "stop"], true);
}

#[test]
fn shared_conditions_check_visibility_and_cycles() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "platforms/BUILD.ts",
        r#"import { configSetting } from "anvix/config";

configSetting({name:"windows",values:{os:"windows"}});
configSetting({name:"win64",values:{os:"windows",arch:"x86_64"}});
configSetting({name:"internal",values:{cross:true},visibility:["//visibility:private"]});
"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import { fileGroup } from "anvix/core";
import { select } from "anvix/config";

fileGroup({name:"selected",srcs:select({"//platforms:windows":["windows"],"//platforms:win64":["win64"],"//conditions:default":["fallback"]})});
"#,
    );
    let out = run(
        d,
        &["plan", "--target", "x86_64-pc-windows-gnu", "//..."],
        true,
    );
    let value: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["nodes"]["//:selected"]["srcs"][0], "win64");
    assert_eq!(value["nodes"]["//platforms:win64"]["matches"], true);
    write(
        d,
        "BUILD.ts",
        r#"import { select } from "anvix/config";
select({"//platforms:internal":1,"//conditions:default":0});"#,
    );
    assert!(run(d, &["check"], false).contains("not visible"));
    write(
        d,
        "platforms/BUILD.ts",
        r#"import { select } from "anvix/config";
select({"//:loop":1});"#,
    );
    let err = run(d, &["check"], false);
    assert!(err.contains("package cycle"), "{err}");
}

#[cfg(unix)]
#[test]
fn native_files_and_aliases_preserve_include_paths_and_link_order() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "lib/src/a.cpp",
        "#include \"a.h\"\nint value() {return 42;}",
    );
    write(d, "lib/include/a.h", "int value();");
    write(
        d,
        "lib/BUILD.ts",
        r#"import { alias, packageDefaults, fileGroup, glob } from "anvix/core";
import { library as ccLibrary } from "anvix/cc";

packageDefaults({visibility:["//visibility:private"]});
const sources=fileGroup({name:"sources",srcs:glob(["src/*.cpp"])});
const headers=fileGroup({name:"headers",srcs:glob(["include/*.h"])});
const impl=ccLibrary({name:"impl",srcs:[sources],hdrs:[headers],publicIncludes:["include"]});
alias({name:"api",actual:impl,visibility:["//visibility:public"]});
"#,
    );
    write(
        d,
        "src/main.cpp",
        "#include <a.h>\nint main() {return value() == 42 ? 0 : 1;}",
    );
    write(
        d,
        "src/BUILD.ts",
        r#"import { fileGroup } from "anvix/core";
fileGroup({name:"main",srcs:["main.cpp"]});"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import { alias } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";

const lib=alias({name:"library",actual:"//lib:api"});
const bin=ccBinary({name:"app",srcs:["//src:main"],deps:[lib]});
alias({name:"run",actual:bin});
"#,
    );
    run(d, &["run", "--no-daemon", ":run"], true);
    run(d, &["compdb", ":run"], true);
    let db = fs::read_to_string(d.join("compile_commands.json")).unwrap();
    assert!(
        db.contains("src/main.cpp") && db.contains("src/a.cpp") && db.contains("lib/include"),
        "{db}"
    );
    let json = run(d, &["query", "--kind", "run", "--json", ":run"], true);
    assert!(
        json.contains("\"kind\":\"alias\"") && json.contains("//:run"),
        "{json}"
    );
}

#[test]
fn named_imports_preserve_rule_kinds() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import { binary as ccBinary } from "anvix/cc";

import { binary, library, test } from "anvix/cc";
import { workspace as cargo } from "anvix/cargo";
import { wheel } from "anvix/uv";
import * as go from "anvix/go";
import * as zig from "anvix/zig";
import * as java from "anvix/java";
import * as dart from "anvix/dart";
import * as dotnet from "anvix/dotnet";
import { descriptor } from "anvix/proto";
for (const fn of [cargo, wheel, go.binary, zig.binary, java.binary, dart.test, dotnet.test, descriptor])
  if (typeof fn !== "function") throw Error("missing rule");
const lib = library({ name: "lib", srcs: ["lib.cpp"] });
binary({ name: "app", srcs: ["app.cpp"], deps: [lib] });
ccBinary({ name: "other", srcs: ["other.cpp"] });
test({ name: "unit", srcs: ["test.cpp"], deps: [lib] });
"#,
    );
    assert_eq!(
        run(d, &["query", "--kind", "cc_binary"], true),
        "//:app\n//:other\n"
    );
    write(
        d,
        "BUILD.ts",
        r#"import { binary } from "anvix/cc";
binary({ name: "bad", srcs: [42] });"#,
    );
    assert!(run(d, &["check"], false).contains("TS2322"));
    write(
        d,
        "BUILD.ts",
        r#"cc_binary({ name: "old", srcs: ["a.cpp"] });"#,
    );
    let err = run(d, &["check"], false);
    assert!(err.contains("Cannot find name 'cc_binary'"), "{err}");
}

#[test]
fn deep_alias_chain_is_loaded_and_queried_iteratively() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import { alias, fileGroup } from "anvix/core";

let previous = fileGroup({name:"leaf", srcs:[]});
for (let i = 0; i < 4096; i++) {
    previous = alias({name:"a" + i, actual:previous});
}
"#,
    );
    let labels = run(d, &["query", "rdeps(:a4095, :leaf)"], true);
    assert_eq!(labels.lines().count(), 4097);
    assert!(labels.starts_with("//:leaf\n//:a0\n"));
    assert!(labels.ends_with("//:a4095\n"));
}

#[test]
fn cycle_diagnostic_is_a_closed_path_without_unrelated_ancestors() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import { alias, fileGroup } from "anvix/core";

fileGroup({name:"root", srcs:[":a", ":leaf"]});
fileGroup({name:"a", srcs:[":leaf", ":b"]});
fileGroup({name:"b", srcs:[":a"]});
fileGroup({name:"leaf", srcs:[]});
alias({name:"self", actual:":self"});
"#,
    );
    let err = run(d, &["check", ":root"], false);
    assert!(
        err.contains("dependency cycle: //:a -> //:b -> //:a")
            || err.contains("dependency cycle: //:b -> //:a -> //:b"),
        "{err}"
    );
    let err = run(d, &["check", ":self"], false);
    assert!(
        err.contains("dependency cycle: //:self -> //:self"),
        "{err}"
    );
    run(d, &["check", ":leaf"], true);
}

#[test]
fn lisette_discovers_projects_and_translates_cross_targets() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "lisette.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(d, "src/lib.lis", "");
    assert_eq!(run(d, &["query"], true), "//:build\n//:check\n//:test\n");
    write(d, "src/main.lis", "");
    let plan = run(
        d,
        &["plan", "--target", "aarch64-unknown-linux-gnu", ":app"],
        true,
    );
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    let app = &plan["nodes"]["//:app"];
    assert_eq!(app["tool"], "lis");
    assert_eq!(app["env"]["CGO_ENABLED"], "0");
    assert!(
        app["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "linux/arm64")
    );
    run(d, &["init"], true);
    assert!(
        fs::read_to_string(d.join("BUILD.ts"))
            .unwrap()
            .contains("lisetteBinary")
    );
    run(d, &["check"], true);
}

#[test]
fn lisette_sdk_checks_options_and_reserves_linker_output() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "lisette.toml", "");
    write(
        d,
        "WORKSPACE.ts",
        r#"import { workspace } from "anvix/workspace";
import {lisette} from "anvix/lisette";
workspace({name:"demo",members:[]});
lisette.toolchain({version:"0.13.2"});"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import {binary, check, test} from "anvix/lisette";
binary({name:"app", target:"windows/amd64", goFlags:["-ldflags=-s -w"]});
check({name:"check", denyWarnings:true});
test({name:"test",filter:"codec"});"#,
    );
    let plan = run(d, &["plan"], true);
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    assert_eq!(
        plan["workspace"]["toolchains"]["lis"]["provider"]["package"],
        "lisette"
    );
    let nodes = &plan["nodes"];
    assert_eq!(nodes["//:app"]["out"], "app.exe");
    assert_eq!(
        nodes["//:test"]["args"],
        serde_json::json!(["test", ".", "--filter", "codec"])
    );
    assert_eq!(
        nodes["//:check"]["args"],
        serde_json::json!(["check", ".", "--deny", "warnings"])
    );
    assert!(
        run(
            d,
            &["plan", "--target", "x86_64-unknown-linux-gnu", ":app"],
            false
        )
        .contains("conflicts")
    );
    write(
        d,
        "BUILD.ts",
        r#"import { binary as lisetteBinary } from "anvix/lisette";
lisetteBinary({name:"bad",target:"x86_64"});"#,
    );
    assert!(run(d, &["check"], false).contains("TS2322"));
    write(
        d,
        "BUILD.ts",
        r#"import { binary as lisetteBinary } from "anvix/lisette";
lisetteBinary({name:"bad",goFlags:["-o=other"]});"#,
    );
    assert!(run(d, &["check"], false).contains("output is managed"));
}

#[test]
fn package_matrix_exports_archives_and_checksums() {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "README", "hello");
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
archive({name:"portable",prefix:"Demo",files:{"docs/read me":"README","copy":"README"}});
"#,
    );
    let args = [
        "package",
        "--target",
        "x86_64-unknown-linux-gnu,aarch64-apple-darwin,x86_64-pc-windows-gnu",
    ];
    run(d, &args, true);
    let dist = d.join("dist");
    let windows = "portable-x86_64-pc-windows-gnu.zip";
    let bytes = fs::read(dist.join(windows)).unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    assert_eq!(
        fs::read_to_string(dist.join(format!("{windows}.sha256"))).unwrap(),
        format!("{digest}  {windows}\n")
    );
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    assert_eq!(zip.by_name("Demo/copy").unwrap().size(), 5);
    for platform in ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"] {
        let file = fs::File::open(dist.join(format!("portable-{platform}.tar.gz"))).unwrap();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        let mut entries = tar.entries().unwrap();
        let mut entry = entries.nth(1).unwrap().unwrap();
        assert_eq!(
            entry.path().unwrap().as_ref(),
            Path::new("Demo/docs/read me")
        );
        let mut body = String::new();
        entry.read_to_string(&mut body).unwrap();
        assert_eq!(body, "hello");
    }
    write(d, "README", "changed");
    run(d, &args, true);
    assert_ne!(
        hex::encode(Sha256::digest(fs::read(dist.join(windows)).unwrap())),
        digest
    );
}

#[test]
fn package_rejects_unsafe_paths_and_colliding_exports() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "data", "hello");
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
archive({name:"bad",files:{"../escape":"data"}});"#,
    );
    assert!(run(d, &["package"], false).contains("relative path"));
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
archive({name:"a",out:"same.zip",format:"zip",files:{"file":"data"}});"#,
    );
    assert!(
        run(
            d,
            &[
                "package",
                "--target",
                "aarch64-apple-darwin,x86_64-pc-windows-gnu"
            ],
            false
        )
        .contains("duplicate package filename")
    );
    assert!(!d.join("dist/same.zip").exists());
    write(
        d,
        "BUILD.ts",
        r#"import { fileGroup } from "anvix/core";
import {archive} from "anvix/package";
const group=fileGroup({name:"group",srcs:["data","other"]});
archive({name:"bad",files:{"file":group}});"#,
    );
    assert!(run(d, &["check"], false).contains("must produce a single file"));
    write(
        d,
        "BUILD.ts",
        r#"import {msi} from "anvix/package";
msi({name:"bad",files:{"file":"data"}});"#,
    );
    assert!(run(d, &["check"], false).contains("TS2345"));
}

#[cfg(unix)]
#[test]
fn package_preserves_generated_files_and_app_permissions() {
    use std::io::Read;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import { genRule } from "anvix/core";
import {macApp,archive} from "anvix/package";
const tree=genRule({name:"stage",tool:"sh",args:["-c","mkdir -p '{dir}/Resources' && echo data > '{dir}/Resources/file' && cp /bin/true '{out}'"],out:"demo"});
archive({name:"copy",format:"zip",out:"copy.zip",tree,files:{"demo":tree,"other":tree}});
macApp({name:"app",out:"app.zip",tree,files:{"MacOS/demo":tree},product:"A & B",identifier:"org.example.demo",version:"1.2.3",executable:"demo"});
"#,
    );
    run(d, &["package", "--out-dir", "build"], true);
    let mut zip = zip::ZipArchive::new(fs::File::open(d.join("build/app.zip")).unwrap()).unwrap();
    assert_eq!(zip.len(), 3);
    let mut plist = String::new();
    zip.by_name("A & B.app/Contents/Info.plist")
        .unwrap()
        .read_to_string(&mut plist)
        .unwrap();
    assert!(plist.contains("A &amp; B"));
    assert_ne!(
        zip.by_name("A & B.app/Contents/MacOS/demo")
            .unwrap()
            .unix_mode()
            .unwrap()
            & 0o111,
        0
    );
    assert!(zip.by_name("A & B.app/Contents/Resources/file").is_ok());
    let zip = zip::ZipArchive::new(fs::File::open(d.join("build/copy.zip")).unwrap()).unwrap();
    assert_eq!(zip.len(), 3);
}

#[cfg(target_os = "linux")]
#[test]
fn package_debian_payload_and_metadata() {
    if Command::new("dpkg-deb").arg("--version").output().is_err() {
        return;
    }
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "data", "hello");
    write(
        d,
        "BUILD.ts",
        r#"import {deb} from "anvix/package";
deb({name:"deb",package:"demo",out:"demo.deb",version:"1.0.0",description:"Demo app",
maintainer:"Test <test@example.org>",files:{"usr/share/demo/data":"data"}});"#,
    );
    run(d, &["package", ":deb"], true);
    let output = Command::new("dpkg-deb")
        .current_dir(d)
        .args(["-f", "dist/demo.deb", "Package"])
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"demo\n");
    assert!(
        Command::new("dpkg-deb")
            .current_dir(d)
            .args(["-x", "dist/demo.deb", "extracted"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        fs::read_to_string(d.join("extracted/usr/share/demo/data")).unwrap(),
        "hello"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn package_compressed_disk_image() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::copy("/usr/bin/true", d.join("demo")).unwrap();
    write(
        d,
        "BUILD.ts",
        r#"import {dmg} from "anvix/package";
dmg({name:"disk",out:"Demo.dmg",product:"Demo",identifier:"org.example.demo",
version:"1.0.0",executable:"demo",files:{"MacOS/demo":"demo"}});"#,
    );
    run(d, &["package", ":disk"], true);
    assert!(
        Command::new("hdiutil")
            .current_dir(d)
            .args(["verify", "dist/Demo.dmg"])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore = "requires wixl and msiextract"]
fn package_msi_roundtrip() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "notice", "demo license");
    write(
        d,
        "BUILD.ts",
        r#"import {msi} from "anvix/package";
msi({name:"setup",out:"demo.msi",product:"Demo App",manufacturer:"A & B",
version:"1.2.3",upgradeCode:"ba17be3c-b118-4041-8c7f-64001ac9e12d",
files:{"docs/Read me.txt":"notice"}});"#,
    );
    run(
        d,
        &["package", "--target", "x86_64-pc-windows-gnu", ":setup"],
        true,
    );
    assert!(
        Command::new("msiextract")
            .current_dir(d)
            .args(["-C", "extracted", "dist/demo.msi"])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        fs::read_to_string(d.join("extracted/Demo App/docs/Read me.txt")).unwrap(),
        "demo license"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn inspect_enforces_runtime_policy() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "main.c", "int main(void){return 0;}");
    let configure = |policy: &str| {
        write(
            d,
            "BUILD.ts",
            &format!(
                r#"import {{ genRule }} from "anvix/core";

import {{ app }} from "anvix/package";
const binary = genRule({{name:"player",tool:"cc",srcs:["main.c"],args:["main.c","-o","{{out}}"],out:"demo"}});
app({{name:"runtime",binary,executable:"demo",linux:{{libraries:{{{policy}}}}}}});
"#
            ),
        );
    };
    configure("system:['libc.*']");
    let report = run(d, &["inspect", ":player", "--libs", "--json"], true);
    let value: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(value["binary"], "bin/demo");
    assert_eq!(value["libraries"][0]["kind"], "system");
    configure("exclude:['libc.*']");
    assert!(run(d, &["inspect", ":runtime", "--libs"], true).contains("excluded"));
    configure("");
    assert!(run(d, &["inspect", ":runtime", "--libs"], false).contains("unclassified library"));
    configure("strict:false");
    assert!(run(d, &["inspect", ":runtime", "--libs"], true).contains("unclassified"));
    configure("exclude:['*'],system:['*']");
    assert!(
        run(d, &["inspect", ":runtime", "--libs"], false).contains("conflicting library policies")
    );
    configure("system:['../*']");
    assert!(run(d, &["check"], false).contains("relative path"));
    configure("strict:'true'");
    assert!(run(d, &["check"], false).contains("boolean"));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires patchelf"]
fn app_recurses_and_relocates_sdk_libraries() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "leaf.c", "int leaf(void){return 42;}");
    write(d, "mid.c", "int leaf(void); int mid(void){return leaf();}");
    write(
        d,
        "main.c",
        "int mid(void); int main(void){return mid()!=42;}",
    );
    let config = r#"import { genRule } from "anvix/core";

import { app } from "anvix/package";
const leaf=genRule({name:"leaf",tool:"cc",srcs:["leaf.c"],args:["-shared","-fPIC","leaf.c","-Wl,-soname,libleaf.so","-o","{out}"],out:"libleaf.so"});
const mid=genRule({name:"mid",tool:"cc",srcs:["mid.c"],args:["-shared","-fPIC","mid.c",leaf,"-Wl,-soname,libmid.so","-o","{out}"],out:"libmid.so"});
const binary=genRule({name:"play",tool:"cc",srcs:["main.c"],args:["main.c",mid,"-Wl,--allow-shlib-undefined","-o","{out}"],out:"play"});
app({name:"runtime",binary,executable:"play",linux:{libraries:{
  bundle:{
    mid:{sdk:mid,directory:".",patterns:["libmid.so"]},
    leaf:{sdk:leaf,directory:".",patterns:["libleaf.so"],required:true},
  },system:["libc.*"]
}}});
"#;
    write(d, "BUILD.ts", config);
    let report = run(d, &["inspect", ":play", "--libs", "--json"], true);
    let value: serde_json::Value = serde_json::from_str(&report).unwrap();
    let leaf = value["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["sdk"] == "leaf")
        .unwrap();
    assert_eq!(leaf["requiredBy"][0], "lib/libmid.so");
    let result = run(d, &["build", ":runtime"], true);
    let path = Path::new(result.split_whitespace().last().unwrap())
        .with_file_name("bin")
        .join("play");
    assert!(Command::new(path).env_clear().status().unwrap().success());
    write(d, "BUILD.ts", &config.replace("sdk:leaf", "sdk:mid"));
    assert!(
        run(d, &["inspect", ":play", "--libs"], false).contains("missing or invalid libleaf.so")
    );
    write(
        d,
        "BUILD.ts",
        &config.replace(
            "patterns:[\"libleaf.so\"]",
            "patterns:[\"libleaf.so\",\"absent.so\"]",
        ),
    );
    assert!(
        run(d, &["inspect", ":play", "--libs"], false)
            .contains("missing required import absent.so")
    );
}

#[cfg(unix)]
#[test]
fn signing_stages_once_per_graph_and_verifies_before_export() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::copy("/bin/true", d.join("demo")).unwrap();
    write(d, "rights.plist", "entitlements");
    write(
        d,
        "BUILD.ts",
        r#"
import {archive, macBundle, dmg} from "anvix/package";
import {codesign, signtool, sign} from "anvix/signing";
const bundle = macBundle({name:"bundle",product:"Demo",version:"1",identifier:"org.demo",
  executable:"demo",files:{"MacOS/demo":"demo"}});
const signed = sign({name:"signed",input:bundle,signer:codesign({
  identity:"Test Identity",entitlements:"rights.plist",hardenedRuntime:true,timestamp:false
})});
archive({name:"zip",out:"signed.zip",tree:signed,format:"zip"});
dmg({name:"disk",out:"signed.dmg",bundle:signed});
sign({name:"exe",out:"demo.exe",input:"demo",signer:signtool({
  thumbprint:"a".repeat(40),timestampUrl:"https://example.org/time"
})});
"#,
    );
    for (tool, script) in [
        (
            "codesign",
            r#"
if [ "$1" = --verify ]; then
    test "$2" = --strict
    test -f "$3/Contents/Signature"
    test ! -f fail
else
    test "$1" = --force && test "$2" = --sign
    test "$3" = 'Test Identity'
    test "$4 $5 $6 $7" = '--options runtime --timestamp=none --entitlements'
    test "$(cat "$8")" = entitlements
    echo signed >> calls
    cp calls "$9/Contents/Signature"
fi"#,
        ),
        (
            "hdiutil",
            r#"
test "$1" = create
test -L "$7/Applications"
cp "$7/Demo.app/Contents/Signature" "$8"
"#,
        ),
        (
            "signtool",
            r#"
if [ "$1" = sign ]; then
    test "$2 $3 $4" = '/fd SHA256 /sha1'
    test "$6 $7 $8 $9" = '/tr https://example.org/time /td SHA256'
    echo signed >> "${10}"
else
    test "$1 $2" = 'verify /pa'
    tail -c 7 "$3" | grep -q signed
fi"#,
        ),
    ] {
        write(d, tool, &format!("#!/bin/sh\nset -eu\n{script}\n"));
        fs::set_permissions(d.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env(
                "PATH",
                format!("{}:{}", d.display(), std::env::var("PATH").unwrap()),
            )
            .env_remove("ANVIX_CACHE_URL")
            .args(["package", ":disk", ":zip", ":exe"])
            .output()
            .unwrap()
    };
    for n in 1..=2 {
        let result = build();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let expected = "signed\n".repeat(n);
        assert_eq!(fs::read_to_string(d.join("calls")).unwrap(), expected);
        assert_eq!(
            fs::read_to_string(d.join("dist/signed.dmg")).unwrap(),
            expected
        );
        let mut zip =
            zip::ZipArchive::new(fs::File::open(d.join("dist/signed.zip")).unwrap()).unwrap();
        assert_eq!(
            std::io::read_to_string(zip.by_name("Demo.app/Contents/Signature").unwrap()).unwrap(),
            expected
        );
        assert_eq!(zip.len(), 3);
        assert!(d.join("dist/demo.exe.sha256").is_file());
        assert_eq!(
            fs::read(d.join("demo")).unwrap(),
            fs::read("/bin/true").unwrap()
        );
    }
    write(d, "fail", "");
    assert!(!build().status.success());
    assert_eq!(
        fs::read_to_string(d.join("dist/signed.dmg")).unwrap(),
        "signed\nsigned\n"
    );
}

#[test]
fn signing_rejects_invalid_provider_settings() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "demo", "payload");
    for invalid in [
        r#"gpg({fingerprint:"a".repeat(40),password:"bad"})"#,
        r#"signtool({thumbprint:"a".repeat(40),timestampUrl:"http://invalid"})"#,
        r#"codesign({identity:"-",armor:true})"#,
    ] {
        write(
            d,
            "BUILD.ts",
            &format!(
                r#"import {{sign,gpg,codesign,signtool}} from "anvix/signing";
sign({{name:"signed",input:"demo",out:"demo.sig",signer:{invalid}}});"#
            ),
        );
        assert!(run(d, &["check"], false).contains("error TS"));
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires GnuPG with Ed25519 support"]
fn detached_gpg_signature_roundtrip() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let home = d.join("keys");
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let gpg = |args: &[&str]| {
        Command::new("gpg")
            .env("GNUPGHOME", &home)
            .current_dir(d)
            .arg("--batch")
            .args(args)
            .output()
            .unwrap()
    };
    let key = gpg(&[
        "--passphrase",
        "",
        "--quick-gen-key",
        "Fixture <fixture@example.invalid>",
        "ed25519",
        "sign",
        "1d",
    ]);
    assert!(
        key.status.success(),
        "{}",
        String::from_utf8_lossy(&key.stderr)
    );
    let keys = gpg(&["--with-colons", "--list-secret-keys"]);
    let listing = String::from_utf8(keys.stdout).unwrap();
    let fingerprint = listing
        .lines()
        .find(|line| line.starts_with("fpr:"))
        .unwrap()
        .split(':')
        .nth(9)
        .unwrap();
    write(d, "demo", "payload");
    write(
        d,
        "BUILD.ts",
        &format!(
            r#"
import {{archive}} from "anvix/package";
import {{sign,gpg}} from "anvix/signing";
const input = archive({{name:"plain",out:"demo.zip",format:"zip",files:{{demo:"demo"}}}});
sign({{name:"signature",input,out:"demo.zip.asc",signer:gpg({{fingerprint:"{fingerprint}",armor:true}})}});
"#
        ),
    );
    let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .env("GNUPGHOME", &home)
        .env_remove("ANVIX_CACHE_URL")
        .args(["package", ":plain", ":signature"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let verify = || {
        gpg(&["--verify", "dist/demo.zip.asc", "dist/demo.zip"])
            .status
            .success()
    };
    assert!(d.join("dist/demo.zip.asc.sha256").is_file());
    assert!(verify());
    write(d, "dist/demo.zip", "tampered");
    assert!(!verify());
}

#[test]
fn platform_is_an_explicit_immutable_module() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "rules/platform.ts",
        r#"
import { host, target, config } from "anvix/platform";
export const values = [host.os, host.arch, target.os, target.arch, target.abi, target.triple, config.profile, String(config.cross), String(config.zig), config.package];
"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import { commandRun } from "anvix/core";
import { configSetting, select } from "anvix/config";

import { host, target, config } from "anvix/platform";
import { values } from "./rules/platform.ts";
for (const key of ["__host","__target","__package","__zig","__release","__anvixContext","__anvixNative","host","target","config"]) {
  if (Object.hasOwn(globalThis,key)) throw Error("leaked " + key);
}
if (![host,target,config].every(Object.isFrozen)) throw Error("mutable platform");
if (!config.cross && target !== host) throw Error("native target mismatch");
const android = configSetting({name:"android", values:{os:"android",abi:"android"}});
commandRun({name:"show",tool:"echo",args:[...values,select({[android]:"android","//conditions:default":"other"})]});
"#,
    );
    let native: serde_json::Value =
        serde_json::from_str(&run(d, &["plan", ":show"], true)).unwrap();
    let args = &native["nodes"]["//:show"]["args"];
    assert_eq!(args[0], std::env::consts::OS);
    assert_eq!(args[2], args[0]);
    assert_eq!(args[7], "false");
    assert_eq!(args[8], "false");
    for (triple, os, abi) in [
        ("x86_64-pc-windows-gnu", "windows", "gnu"),
        ("aarch64-apple-darwin", "macos", "unknown"),
        ("aarch64-unknown-linux-musl", "linux", "musl"),
        ("aarch64-linux-android", "android", "android"),
        ("wasm32-wasip1", "wasi", "unknown"),
    ] {
        let plan: serde_json::Value = serde_json::from_str(&run(
            d,
            &["plan", "--debug", "--target", triple, "--zig", ":show"],
            true,
        ))
        .unwrap();
        let args = &plan["nodes"]["//:show"]["args"];
        assert_eq!(args[0], std::env::consts::OS);
        assert_eq!(args[2], os);
        assert_eq!(args[3], triple.split('-').next().unwrap());
        assert_eq!(args[4], abi);
        assert_eq!(args[5], triple);
        assert_eq!(args[6], "debug");
        assert_eq!(args[7], "true");
        assert_eq!(args[8], "true");
        assert_eq!(args[10], if os == "android" { "android" } else { "other" });
    }
    write(
        d,
        "BUILD.ts",
        "void [__host, __target, __release, __zig, __package, __anvixContext, __settings, __visibility, __workspaces];",
    );
    let error = run(d, &["check"], false);
    for key in [
        "__host",
        "__target",
        "__release",
        "__zig",
        "__package",
        "__anvixContext",
        "__settings",
        "__visibility",
        "__workspaces",
    ] {
        assert!(error.contains(key), "{error}");
    }
}

#[test]
fn sdk_bindings_require_imports_in_every_module() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"
        import {genRule, type Artifact} from "anvix/core";
        import {configSetting} from "anvix/config";
        import {workspace} from "anvix/workspace";
        import "./rules/shared.ts";
        const result: Artifact = genRule({name:"demo", tool:"touch", args:["{out}"], out:"demo"});
    "#,
    );
    write(
        d,
        "rules/shared.ts",
        r#"
        for (const key of ["__emit", "__emitCommands", "__commandBuffer", "__glob", "__externalGlob", "__readSetting", "build", "genRule", "glob", "workspace", "configSetting", "ccBinary"]) {
          if (key in globalThis) throw Error("Unexpected global " + key);
        }
    "#,
    );
    run(d, &["check"], true);
    write(
        d,
        "rules/shared.ts",
        "const value: Artifact = genRule({}); workspace({}); configSetting({});",
    );
    let error = run(d, &["check"], false);
    for name in ["Artifact", "genRule", "workspace", "configSetting"] {
        assert!(
            error.contains(&format!("Cannot find name '{name}'")),
            "{error}"
        );
    }
    let legacy = tempdir().unwrap();
    write(legacy.path(), "build.ts", "build({bin:'x',cpp:[]});");
    assert!(run(legacy.path(), &["check"], false).contains("Cannot find name 'build'"));
}

#[cfg(unix)]
#[test]
fn genrule_packages_export_only_the_declared_file_and_checksum() {
    use sha2::{Digest, Sha256};
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "WORKSPACE.ts",
        r#"import {workspace} from "anvix/workspace";
workspace({name:"demo",members:["packaging"]});"#,
    );
    write(
        d,
        "packaging/BUILD.ts",
        r#"import {genRule,fileGroup} from "anvix/core";
const inputs=fileGroup({name:"inputs",srcs:["payload"]});
genRule({name:"installer",package:true,tool:"cp",srcs:[inputs],
    args:["{src:0}","{out}"],out:"linux/demo.deb"});
genRule({name:"ordinary",tool:"cp",srcs:["payload"],
    args:["{src:0}","{out}"],out:"ordinary.deb"});
genRule({name:"disabled",package:false,tool:"cp",srcs:["payload"],
    args:["{src:0}","{out}"],out:"disabled.deb"});"#,
    );
    let bytes = b"\0\xffinstaller\n";
    fs::write(d.join("packaging/payload"), bytes).unwrap();
    let label = "//packaging:installer";
    run(d, &["build", label, "--no-daemon"], true);
    run(d, &["package", label], true);
    run(d, &["package", "--out-dir", "release"], true);
    for dir in ["dist", "release"] {
        let dest = d.join(dir);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        assert_eq!(fs::read(dest.join("demo.deb")).unwrap(), bytes);
        assert_eq!(
            fs::read_to_string(dest.join("demo.deb.sha256")).unwrap(),
            format!("{}  demo.deb\n", hex::encode(Sha256::digest(bytes)))
        );
    }
    for name in ["//packaging:ordinary", "//packaging:disabled"] {
        assert!(run(d, &["package", name], false).contains("is not a package target"));
    }
    let built = run(d, &["build", "--no-daemon"], true);
    assert!(
        built.contains("//packaging:ordinary") && !built.contains(label),
        "{built}"
    );
}

#[cfg(unix)]
#[test]
fn genrule_packages_reserve_filenames_across_platforms_and_checksums() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "payload", "data");
    let rule = r#"import {genRule} from "anvix/core";
genRule({name:"installer",package:true,tool:"cp",srcs:["payload"],args:["{src:0}","{out}"],out:"installer"});"#;
    write(d, "BUILD.ts", rule);
    assert!(
        run(
            d,
            &[
                "package",
                "--target",
                "x86_64-unknown-linux-gnu,aarch64-apple-darwin",
                ":installer"
            ],
            false
        )
        .contains("duplicate package filename")
    );
    assert!(!d.join("dist").exists());
    for out in ["installer", "installer.sha256"] {
        write(
            d,
            "BUILD.ts",
            &format!(
                r#"{rule}
genRule({{name:"other",package:true,tool:"cp",srcs:["payload"],args:["{{src:0}}","{{out}}"],out:"other/{out}"}});"#
            ),
        );
        assert!(
            run(d, &["package", ":installer", ":other"], false)
                .contains("duplicate package filename")
        );
        assert!(!d.join("dist").exists());
    }
    write(
        d,
        "BUILD.ts",
        &rule.replace("package:true", "package:'true'"),
    );
    assert!(run(d, &["check"], false).contains("TS2322"));
}

#[test]
fn systemd_services_are_literal_composable_package_inputs() {
    use std::io::Read;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = r#"import {service} from "anvix/systemd";
import {archive} from "anvix/package";
const db=service({name:"db",out:"demo-db.service",scope:"system",user:"demo",executable:"/opt/db"});
const api=service({
  name:"api",scope:"system",user:"demo",group:"apps",package:true,
  executable:"/opt/demo server",args:["a b","$HOME","%i",'{out}',"",";",'a"b',"a\\b"],
  after:[db.unit,"network.target"],requires:[db.unit],workingDirectory:"/var/lib/demo",
  environment:{Z:"test",A:'a "b" 100%'},environmentFile:"/etc/demo.env",
  memoryMax:"128M",cpuQuotaPercent:50,noNewPrivileges:true,protectSystem:"strict",
  wantedBy:["multi-user.target"],restart:"on-failure",restartSec:3
});
service({name:"client",scope:"user",package:true,executable:"/usr/bin/true",wantedBy:["default.target"]});
archive({name:"units",format:"zip",out:"units.zip",files:{[api.unit]:api,[db.unit]:db}});"#;
    write(d, "BUILD.ts", script);
    run(d, &["package"], true);
    let file = d.join("dist/api.service");
    let body = fs::read_to_string(&file).unwrap();
    assert_eq!(
        body,
        r#"[Unit]
After=demo-db.service network.target
Requires=demo-db.service

[Service]
Type=exec
User=demo
Group=apps
WorkingDirectory=/var/lib/demo
EnvironmentFile=/etc/demo.env
Environment="A=a \"b\" 100%%"
Environment="Z=test"
ExecStart=":/opt/demo server" "a b" "$HOME" "%%i" "{out}" "" \; "a\"b" "a\\b"
Restart=on-failure
RestartSec=3s
MemoryMax=128M
CPUQuota=50%
NoNewPrivileges=yes
ProtectSystem=strict

[Install]
WantedBy=multi-user.target
"#
    );
    assert!(d.join("dist/api.service.sha256").is_file());
    assert!(!d.join("dist/demo-db.service").exists());
    let user = fs::read_to_string(d.join("dist/client.service")).unwrap();
    assert!(user.contains("WantedBy=default.target") && !user.contains("User="));
    let mut zip = zip::ZipArchive::new(fs::File::open(d.join("dist/units.zip")).unwrap()).unwrap();
    assert_eq!(zip.len(), 2);
    let mut archived = String::new();
    zip.by_name("api.service")
        .unwrap()
        .read_to_string(&mut archived)
        .unwrap();
    assert_eq!(body, archived);
    write(d, "BUILD.ts", &script.replace("128M", "256M"));
    run(d, &["package", ":api"], true);
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        body.replace("128M", "256M")
    );
}

#[test]
fn systemd_rejects_invalid_settings_before_execution() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for (options, diagnostic) in [
        (r#"scope:"user",user:"root""#, "error TS"),
        (r#"scope:"system""#, "error TS"),
        (
            r#"scope:"user",type:"oneshot",restart:"always""#,
            "error TS",
        ),
        (
            r#"scope:"user",description:"bad\nExecStart=/bad""#,
            "single line",
        ),
        (r#"scope:"user",args:["x\n[Install]"]"#, "single line"),
        (r#"scope:"user",out:"../other.service""#, "invalid unit"),
        (
            r#"scope:"user",environment:{"BAD KEY":"value"}"#,
            "environment key",
        ),
        (
            r#"scope:"user",workingDirectory:"/var/../etc""#,
            "absolute installation path",
        ),
    ] {
        write(
            d,
            "BUILD.ts",
            &format!(
                r#"import {{service}} from "anvix/systemd";
service({{name:"bad",executable:"/usr/bin/true",{options}}});"#
            ),
        );
        let error = run(d, &["check"], false);
        assert!(error.contains(diagnostic), "{options}: {error}");
    }
}

#[test]
fn launchd_and_winsw_service_artifacts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import {agent,daemon} from "anvix/launchd";
import {service,winsw} from "anvix/windows";
const user=agent({name:"login",label:"org.demo.login",executable:"/opt/demo",runAtLoad:true,package:true});
const sys=daemon({name:"server",label:"org.demo.api",user:"demo",executable:"/opt/demo",
args:["<&","😀"],environment:{Z:"end",A:"start"},keepAlive:false,package:true});
if(user.directory!=="LaunchAgents" || sys.directory!=="LaunchDaemons") throw Error("job scope");
const wrapper=service({name:"runner",provider:winsw(),start:"automatic",account:"LocalService",
executable:"%BASE%\\demo.exe",args:["--arg","a & b",'x"y',"z w\\",""],restartOnFailure:true,package:true});
if(wrapper.xml!=="runner.xml"||wrapper.wrapper!=="runner.exe") throw Error("wrapper");
"#,
    );
    run(d, &["package"], true);
    let read = |name: &str| fs::read_to_string(d.join("dist").join(name)).unwrap();
    let api = read("org.demo.api.plist");
    assert!(api.contains("<string>&lt;&amp;</string>") && api.contains("<string>😀</string>"));
    assert!(api.contains("<key>UserName</key>") && api.contains("<false/>"));
    assert!(api.find("<key>A</key>").unwrap() < api.find("<key>Z</key>").unwrap());
    let user = read("org.demo.login.plist");
    assert!(user.contains("<key>RunAtLoad</key>") && !user.contains("<key>UserName</key>"));
    #[cfg(target_os = "macos")]
    assert!(
        Command::new("plutil")
            .current_dir(d)
            .args([
                "-lint",
                "dist/org.demo.api.plist",
                "dist/org.demo.login.plist"
            ])
            .status()
            .unwrap()
            .success()
    );
    let xml = read("runner.xml");
    assert!(xml.contains(r#"<arguments>--arg &quot;a &amp; b&quot; &quot;x\&quot;y&quot; &quot;z w\\&quot; &quot;&quot;</arguments>"#),"{xml}");
    assert!(
        xml.contains(r"<username>NT AUTHORITY\LocalService</username>")
            && xml.contains(r#"<onfailure action="restart""#)
    );
}

const WINDOWS_SETUP: &str = r#"import {native,service} from "anvix/windows";
import {msi} from "anvix/package";
const svc=service({name:"demo",displayName:"A & B",provider:native(),start:"automatic",
    startOnInstall:true,account:"LocalService",args:["--port","80"],executable:"bin/demo.exe"});
msi({name:"setup",out:"demo.msi",product:"Demo App",manufacturer:"Example",
version:"1.2.3",upgradeCode:"ba17be3c-b118-4041-8c7f-64001ac9e12d",services:[svc],
files:{"bin/demo.exe":"payload"}});
"#;

#[test]
fn service_providers_check_identity_and_install_layout() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "payload", "test");
    for (script, expected) in [
        (
            WINDOWS_SETUP.replace("start:\"automatic\"", "start:\"disabled\""),
            "error TS",
        ),
        (
            WINDOWS_SETUP.replace("startOnInstall:true", "restartOnFailure:true"),
            "error TS",
        ),
        (
            WINDOWS_SETUP.replace("files:{\"bin/demo.exe\"", "files:{\"other.exe\""),
            "explicit files entry",
        ),
        (
            WINDOWS_SETUP.replace("services:[svc]", "services:[svc,svc]"),
            "duplicate MSI service",
        ),
        (
            r#"import {agent} from "anvix/launchd";
agent({name:"a",label:"org.demo",executable:"/opt/demo",user:"root"});"#
                .into(),
            "error TS",
        ),
        (
            r#"import {daemon} from "anvix/launchd";
daemon({name:"a",label:"../demo",executable:"/opt/demo"});"#
                .into(),
            "invalid launchd label",
        ),
    ] {
        write(d, "BUILD.ts", &script);
        let err = run(d, &["check"], false);
        assert!(err.contains(expected), "{err}");
    }
}

#[test]
#[ignore = "requires wixl and msiinfo"]
fn native_service_msi_tables() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "payload", "test");
    write(d, "BUILD.ts", WINDOWS_SETUP);
    run(
        d,
        &["package", "--target", "x86_64-pc-windows-gnu", ":setup"],
        true,
    );
    let table = |name: &str| {
        let out = Command::new("msiinfo")
            .current_dir(d)
            .args(["export", "dist/demo.msi", name])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let install = table("ServiceInstall");
    assert!(
        install.contains("\tdemo\tA & B\t16\t2\t1\t")
            && install.contains("NT AUTHORITY\\LocalService\t\t--port 80\tC0\t"),
        "{install}"
    );
    assert!(table("ServiceControl").contains("\tdemo\t163\t\t1\tC0"));
}

#[cfg(unix)]
#[test]
fn package_checksums_are_export_only_and_cover_cache_hits() {
    use sha2::{Digest, Sha256};
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("data"), vec![0x85; 131_073]).unwrap();
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
import {genRule} from "anvix/core";
archive({name:"builtin",format:"zip",out:"demo.zip",files:{"payload":"data"}});
genRule({name:"custom",package:true,tool:"sh",srcs:["data"],
args:["-c","echo built >> count && cp data '{out}'"],out:"sub/my app.deb"});"#,
    );
    run(d, &["package"], true);
    let verify = |dir: &str, sha: bool, blake: bool| {
        let dir = d.join(dir);
        for file in ["demo.zip", "my app.deb"] {
            let data = fs::read(dir.join(file)).unwrap();
            for (algorithm, selected, hash) in [
                ("sha256", sha, hex::encode(Sha256::digest(&data))),
                ("blake3", blake, blake3::hash(&data).to_hex().to_string()),
            ] {
                let sidecar = dir.join(format!("{file}.{algorithm}"));
                assert_eq!(sidecar.exists(), selected);
                if selected {
                    assert_eq!(
                        fs::read_to_string(sidecar).unwrap(),
                        format!("{hash}  {file}\n")
                    );
                }
            }
        }
    };
    verify("dist", true, false);
    run(
        d,
        &[
            "package",
            "--checksums",
            "sha256,blake3",
            "--out-dir",
            "dual",
        ],
        true,
    );
    verify("dual", true, true);
    fs::write(d.join("dual/demo.zip.blake3"), "broken").unwrap();
    run(
        d,
        &[
            "package",
            "--out-dir",
            "dual",
            "--checksums",
            "blake3,sha256",
        ],
        true,
    );
    verify("dual", true, true);
    run(
        d,
        &["package", "--checksums", "blake3", "--out-dir", "only"],
        true,
    );
    verify("only", false, true);
    assert_eq!(fs::read_to_string(d.join("count")).unwrap(), "built\n");
    write(d, "data", "changed");
    run(
        d,
        &[
            "package",
            "--checksums",
            "sha256,blake3",
            "--out-dir",
            "dual",
        ],
        true,
    );
    verify("dual", true, true);
    assert_eq!(
        fs::read_to_string(d.join("dual/my app.deb")).unwrap(),
        "changed"
    );
}

#[test]
fn package_checksums_reject_bad_lists_before_analysis() {
    let tmp = tempdir().unwrap();
    for list in ["md5", "sha256,", "sha256,sha256", "blake3,,sha256"] {
        let error = run(tmp.path(), &["package", "--checksums", list], false);
        assert!(error.contains("--checksums"), "{error}");
        assert!(!tmp.path().join("dist").exists());
    }
}

#[cfg(unix)]
#[test]
fn package_reserves_blake3_sidecars_only_when_requested() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "data", "example");
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
import {genRule} from "anvix/core";
archive({name:"builtin",format:"zip",out:"a.zip",files:{"payload":"data"}});
genRule({name:"other",package:true,tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"a.zip.blake3"});"#,
    );
    assert!(
        run(d, &["package", "--checksums", "sha256,blake3"], false)
            .contains("duplicate package filename a.zip.blake3")
    );
    assert!(!d.join("dist").exists());
    run(d, &["package"], true);
    assert_eq!(
        fs::read_to_string(d.join("dist/a.zip.blake3")).unwrap(),
        "example"
    );
}

#[test]
fn cargo_binary_runs_standalone_xtask_and_caches_host_generation() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "xtask/Cargo.toml",
        "[package]\nname='task-driver'\nversion='0.1.0'\nedition='2021'\n[workspace]\n",
    );
    let main = r#"use std::{env,fs};
fn main() {
    let args:Vec<_>=env::args().skip(1).collect();
    match args[0].as_str() {
        "print" => println!("{} {}", env::var("MODE").unwrap(),args[1]),
        "generate" => {
            assert_eq!(env::var("MODE").unwrap(),"gen");
            assert!(!std::path::Path::new("forbid-generation").exists());
            let body=fs::read_to_string(&args[1]).unwrap();
            fs::write(&args[2],format!("v1 {body}")).unwrap();
        }
        _ => panic!(),
    }
}"#;
    write(d, "xtask/src/main.rs", main);
    write(d, "input", "one");
    let script = r#"import {rust} from "anvix/rust";
import {commandRun} from "anvix/core";
const task=rust.binary({name:"tools",manifest:"xtask/Cargo.toml"});
task.run({name:"print",args:["print"],env:{MODE:"run"}});
const data=task.generate({name:"generate",srcs:["input"],args:["generate","{src:0}","{out}"],env:{MODE:"gen"},out:"data.txt"});
commandRun({name:"read",tool:task,args:["print",data],env:{MODE:"path"}});
"#;
    write(d, "BUILD.ts", script);
    let invoke = || {
        run(
            d,
            &["run", "--no-daemon", ":print", "--", "with spaces"],
            true,
        )
    };
    assert!(invoke().contains("run with spaces"));
    assert!(invoke().contains("run with spaces"));
    let generate = || {
        let out = run(d, &["run", "--no-daemon", ":read"], true);
        let file = out.lines().find_map(|s| s.strip_prefix("path ")).unwrap();
        (fs::read_to_string(file).unwrap(), file.to_string())
    };
    let first = generate();
    assert_eq!(first.0, "v1 one");
    write(d, "forbid-generation", "");
    assert_eq!(generate(), first);
    fs::remove_file(d.join("forbid-generation")).unwrap();
    write(d, "input", "two");
    assert_eq!(generate().0, "v1 two");
    write(d, "xtask/src/main.rs", &main.replace("v1", "v2"));
    assert_eq!(generate().0, "v2 two");
    let plan = run(
        d,
        &["plan", "--target", "aarch64-unknown-linux-gnu", ":generate"],
        true,
    );
    let graph: serde_json::Value = serde_json::from_str(&plan).unwrap();
    let nodes = &graph["nodes"];
    assert_eq!(nodes["//:generate"]["deps"][0], "//:tools[host]");
    assert_eq!(nodes["//:tools[host]"]["bin"], "task-driver");
    assert!(nodes["//:tools[host]"]["target"].is_null());
    run(
        d,
        &[
            "build",
            "--no-daemon",
            "--target",
            "aarch64-unknown-linux-gnu",
            ":generate",
        ],
        true,
    );
}

#[test]
fn binary_providers_share_executable_methods_only_on_programs() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = r#"import { type Executable, toolBuild } from "anvix/core";
import * as cc from "anvix/cc";
import * as go from "anvix/go";
import * as zig from "anvix/zig";
import * as java from "anvix/java";
import * as dotnet from "anvix/dotnet";
import * as dart from "anvix/dart";
import * as lisette from "anvix/lisette";
const programs: Executable[] = [
  cc.binary({name:"cpp",srcs:["main.cpp"]}),
  go.binary({name:"golang"}),
  zig.binary({name:"ziglang",entry:"main.zig"}),
  dart.binary({name:"dartlang",entry:"main.dart"}),
  java.binary({name:"jvm",mainClass:"app.Main",srcs:["Main.java"]}),
  dotnet.binary({name:"clr",project:"demo.csproj"}),
  lisette.binary({name:"lis"}),
];
for (const [i, program] of programs.entries()) {
  program.run({name:"execute" + i,args:[]});
  program.generate({name:"generated" + i,args:["{out}"],out:"output"});
}
"#;
    for path in ["main.cpp", "Main.java", "lisette.toml"] {
        write(d, path, "");
    }
    write(d, "BUILD.ts", script);
    run(d, &["check"], true);
    for artifact in [
        r#"cc.library({name:"notRunnable",srcs:["main.cpp"]})"#,
        r#"toolBuild({name:"data",tool:"cp",args:["main.cpp","{out}"],out:"data"})"#,
    ] {
        write(
            d,
            "BUILD.ts",
            &format!("{script}\n{artifact}.run({{name:'bad',args:[]}});"),
        );
        let err = run(d, &["check"], false);
        assert!(err.contains("TS2339"), "{err}");
    }
}

#[test]
#[cfg(unix)]
fn executable_launcher_resolves_snapshot_and_invalidates_cached_actions() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "program",
        r#"set -eu
test -f "$1/nested/program"
if test "$3" = print; then echo "$2 $4"; else echo "$2" > "$3"; fi
"#,
    );
    let script = r#"import {toolBuild,commandRun} from "anvix/core";
const executable=toolBuild({name:"driver",tool:"cp",args:["program","{out}"],
  out:"nested/program",executable:true,launcher:["sh","{out}","{dir}","first"]});
executable.run({name:"show",args:["print"]});
const data=executable.generate({name:"write",args:["{out}"],out:"message"});
commandRun({name:"read",tool:"cat",args:[data]});
"#;
    write(d, "BUILD.ts", script);
    assert!(
        run(d, &["run", "--no-daemon", ":show", "--", "argument"], true).contains("first argument")
    );
    assert_eq!(
        run(d, &["run", "--no-daemon", ":read"], true).trim(),
        "first"
    );
    write(d, "BUILD.ts", &script.replace("first", "second"));
    assert_eq!(
        run(d, &["run", "--no-daemon", ":read"], true).trim(),
        "second"
    );
}

#[test]
fn shared_zig_provider_is_explicit_and_checks_conflicts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "Cargo.toml",
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n",
    );
    write(d, "src/main.rs", "fn main() {}");
    write(d, "a.c", "int f(void) {return 0;}");
    let provider = r#"import {zig} from "anvix/zig";
import {rust} from "anvix/rust";
import * as cc from "anvix/cc";
import {commandRun} from "anvix/core";
const linux=zig.toolchain({target:"aarch64-unknown-linux-gnu",glibc:"2.28"});
"#;
    let build = r#"const native=cc.library({name:"native",srcs:["a.c"],toolchain:linux});
rust.binary({name:"demo",toolchain:linux,deps:[native]});
linux.cmake({name:"cmake"});
linux.meson({name:"meson"});
commandRun({name:"autotools",tool:"configure",args:[],env:linux.autotools});
"#;
    write(d, "BUILD.ts", &format!("{provider}{build}"));
    let plan = run(d, &["plan", ":demo", ":autotools"], true);
    let value: serde_json::Value = serde_json::from_str(&plan).unwrap();
    let nodes = &value["nodes"];
    assert_eq!(nodes["//:demo"]["target"], "aarch64-unknown-linux-gnu.2.28");
    assert_eq!(nodes["//:native"]["cross"]["glibc"], "2.28");
    assert_eq!(nodes["//:native"]["cross"]["zig"], true);
    assert_eq!(
        nodes["//:autotools"]["env"]["CXX"],
        "zig c++ -target aarch64-linux-gnu.2.28"
    );
    let files = run(d, &["build", "--no-daemon", ":meson", ":cmake"], true);
    for label in ["//:meson ", "//:cmake "] {
        let path = files.lines().find_map(|s| s.strip_prefix(label)).unwrap();
        assert!(
            fs::read_to_string(path)
                .unwrap()
                .contains("aarch64-linux-gnu.2.28")
        );
    }
    for (target, version) in [
        ("aarch64-unknown-linux-gnu", "2.35"),
        ("x86_64-unknown-linux-gnu", "2.28"),
    ] {
        let error = run(
            d,
            &[
                "plan", "--target", target, "--zig", "--glibc", version, ":native",
            ],
            false,
        );
        assert!(error.contains("conflicts"), "{error}");
    }
    for invalid in [
        r#"cc.binary({name:"bad",srcs:["a.c"],toolchain:linux,clang:true});"#,
        r#"rust.binary({name:"bad",toolchain:linux,target:"x86_64-unknown-linux-gnu"});"#,
        r#"rust.binary({name:"bad",toolchain:linux,builder:{kind:"zigbuild"}});"#,
        r#"zig.toolchain({target:"aarch64-unknown-linux-musl",glibc:"2.28"});"#,
    ] {
        write(d, "BUILD.ts", &format!("{provider}{invalid}"));
        let error = run(d, &["check"], false);
        assert!(error.contains("TS2"), "{error}");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn app_max_glibc_rejects_newer_elf_without_changing_compilers() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "main.c",
        "#include <stdio.h>\nint main(void){puts(\"ok\");}",
    );
    let script = r#"import {binary} from "anvix/cc";
import {app} from "anvix/package";
const exe=binary({name:"demo",srcs:["main.c"]});
app({name:"runtime",binary:exe,executable:"demo",linux:{maxGlibc:"2.99",libraries:{strict:false}}});"#;
    write(d, "BUILD.ts", script);
    run(d, &["build", "--no-daemon", ":runtime"], true);
    write(d, "BUILD.ts", &script.replace("2.99", "2.0"));
    let error = run(d, &["build", "--no-daemon", ":runtime"], false);
    assert!(
        error.contains("requires GLIBC_") && error.contains("exceeds maxGlibc 2.0"),
        "{error}"
    );
    write(d, "BUILD.ts", &script.replace("2.99", "2.65536"));
    assert!(run(d, &["check"], false).contains("maxGlibc"));
}

#[test]
fn native_provider_rejects_invalid_combinations_and_paths() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for invalid in [
        r#"native.library({sdk:":sdk",linkage:"static",files:["lib/a.so"]});"#,
        r#"native.library({sdk:":sdk",linkage:"shared",files:["lib/a.a"]});"#,
        r#"native.library({sdk:":sdk",linkage:"headers",includes:["include"],files:["lib/a.a"]});"#,
        r#"native.library({sdk:":sdk",linkage:"static",files:[]});"#,
        r#"native.sysroot({sdk:":sdk",glibc:"2.28"});"#,
    ] {
        write(
            d,
            "BUILD.ts",
            &format!("import {{native}} from 'anvix/native';\n{invalid}"),
        );
        let err = run(d, &["check"], false);
        assert!(err.contains("error TS"), "{invalid} {err}");
    }
    for path in ["../dir", "/usr/lib", "lib/../../etc"] {
        write(
            d,
            "BUILD.ts",
            &format!(
                r#"import {{native}} from "anvix/native";
import {{commandRun}} from "anvix/core";
commandRun({{name:"app",tool:"true",args:[],native:{{sysroot:native.sysroot({{sdk:":sdk",directory:"{path}"}})}}}});"#
            ),
        );
        let err = run(d, &["plan", ":app"], false);
        assert!(err.contains("project-relative"), "{err}");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn native_fixture(d: &Path) {
    write(
        d,
        "sdk.sh",
        r#"set -eu
mkdir -p "$1"/{include,lib,sys/usr/include,sys/usr/lib/pkgconfig}
echo '#define OFFSET 2' > "$1/sys/usr/include/target.h"
echo 'int value(void);' > "$1/include/api.h"
echo 'int leaf(void); int value(void){return leaf();}' | gcc -x c - -c -o "$1/value.o"
gcc -c leaf.c -o "$1/leaf.o"
ar rcs "$1/lib/libvalue.a" "$1/value.o"
ar rcs "$1/sys/usr/lib/libleaf.a" "$1/leaf.o"
echo 'int value(void){return 99;}' | gcc -shared -fPIC -Wl,-soname,libvalue.so.1 -x c - -o "$1/lib/libvalue.so.1"
echo 'Name: sysfixture
Description: isolated target
Version: 1.0
Libs: -L/usr/lib -lleaf' > "$1/sys/usr/lib/pkgconfig/sysfixture.pc"
touch "$1/ready"
"#,
    );
    write(d, "leaf.c", "int leaf(void){return 40;}");
    write(
        d,
        "wrapper.c",
        "#include <target.h>\n#include <api.h>\nint answer(void){return value()+OFFSET;}",
    );
    write(
        d,
        "main.c",
        "int answer(void);int main(){return answer()!=42;}",
    );
    write(
        d,
        "direct.c",
        "#include <api.h>\nint main(){return value()!=40;}",
    );
    write(
        d,
        "BUILD.ts",
        r#"import {alias,genRule,commandRun} from "anvix/core";
import {native} from "anvix/native";
import * as cc from "anvix/cc";
import {rust} from "anvix/rust";
const tree=genRule({name:"tree",tool:"bash",srcs:["sdk.sh","leaf.c"],args:["sdk.sh","{dir}"],out:"ready"});
const sdk=alias({name:"sdk",actual:tree});
const sysroot=native.sysroot({sdk,directory:"sys",includeDirs:["usr/include"],libraryDirs:["usr/lib"]});
const headers=native.library({sdk,linkage:"headers",includes:["include"]});
const leaf=native.library({sdk,linkage:"static",files:["sys/usr/lib/libleaf.a"],linkFlags:["-pthread"]});
const value=native.library({sdk,linkage:"static",files:["lib/libvalue.a"],deps:[headers,leaf]});
const shared=native.library({sdk,linkage:"shared",files:["lib/libvalue.so.1"]});
const inputs={sysroot,libraries:[value]};
const wrapper=cc.library({name:"wrapper",srcs:["wrapper.c"],native:inputs});
cc.binary({name:"app",srcs:["main.c"],deps:[wrapper],native:{sysroot}});
cc.binary({name:"dyn",srcs:["direct.c"],native:{libraries:[shared,headers]}});
cc.binary({name:"missing",srcs:["direct.c"],native:{libraries:[
  native.library({sdk,linkage:"static",files:["lib/not-there.a"]})
]}});
rust.binary({name:"demo",deps:[wrapper],native:{sysroot}});
genRule({name:"external",tool:"gcc",native:inputs,srcs:["direct.c"],
args:["{native:cflags}","direct.c","{native:ldflags}","{native:libs}","-o","{out}"],out:"external"});
commandRun({name:"probe",tool:"bash",native:inputs,env:{CFLAGS:"-O1"},args:["-ec",
'test "$PKG_CONFIG_SYSROOT_DIR" = "$1";test -z "$PKG_CONFIG_PATH";pkg-config --exists sysfixture;[[ "$CFLAGS" == -O1* ]];[[ "$CXXFLAGS" == *--sysroot=* ]];[[ "$LIBS" == *libvalue.a*libleaf.a*-pthread ]];[[ "$LDFLAGS" == *--sysroot=* ]]',"probe","{sysroot}"]});
"#,
    );
    write(
        d,
        "Cargo.toml",
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2024'\n",
    );
    write(
        d,
        "src/main.rs",
        r#"unsafe extern "C" {fn answer()->i32;} fn main(){println!("{}",unsafe{answer()});}"#,
    );
}

#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn native_provider_builds_with_sysroot_and_tracks_sdk_revisions() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    native_fixture(d);
    let plan = run(d, &["plan", ":app"], true);
    let nodes = &serde_json::from_str::<serde_json::Value>(&plan).unwrap()["nodes"];
    assert!(nodes["//:app"]["cross"].is_null());
    assert_eq!(nodes["//:wrapper"]["deps"], serde_json::json!(["//:sdk"]));
    run(d, &["run", "--no-daemon", ":probe"], true);
    run(d, &["compdb", ":app"], true);
    let db = fs::read_to_string(d.join("compile_commands.json")).unwrap();
    assert!(
        db.contains("--sysroot=") && db.contains("sys/usr/include"),
        "{db}"
    );
    run(d, &["run", "--no-daemon", ":app"], true);
    let log = run(
        d,
        &["build", "--no-daemon", ":dyn", ":external", ":tree"],
        true,
    );
    let path = |label: &str| {
        Path::new(
            log.lines()
                .find_map(|line| line.strip_prefix(label))
                .unwrap(),
        )
    };
    assert!(
        Command::new(path("//:external "))
            .status()
            .unwrap()
            .success()
    );
    let lib = path("//:tree ").parent().unwrap().join("lib");
    assert_eq!(
        Command::new(path("//:dyn "))
            .env("LD_LIBRARY_PATH", lib)
            .status()
            .unwrap()
            .code(),
        Some(1)
    );
    let err = run(d, &["build", "--no-daemon", ":missing"], false);
    assert!(err.contains("lib/not-there.a"), "{err}");
    let rust = || run(d, &["run", "--no-daemon", ":demo"], true);
    assert_eq!(rust().trim(), "42");
    let build = fs::read_to_string(d.join("BUILD.ts")).unwrap();
    write(
        d,
        "BUILD.ts",
        &build.replace("-pthread", "-lmissing_anvix_link_flag"),
    );
    let diag = run(d, &["build", "--no-daemon", ":app"], false);
    assert!(diag.contains("missing_anvix_link_flag"), "{diag}");
    write(d, "BUILD.ts", &build);
    write(d, "leaf.c", "int leaf(void){return 41;}");
    assert_eq!(rust().trim(), "43");
    run(d, &["run", "--no-daemon", ":app"], false);
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[ignore = "requires Zig"]
fn native_provider_zig_sysroot_library_search() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    native_fixture(d);
    let build = fs::read_to_string(d.join("BUILD.ts")).unwrap();
    write(
        d,
        "BUILD.ts",
        &(build
            + r#"
import {zig} from "anvix/zig";
cc.binary({name:"zig",srcs:["direct.c"],linkFlags:["-lleaf"],
  toolchain:zig.toolchain({target:"x86_64-unknown-linux-gnu",glibc:"2.28"}),
  native:{sysroot,libraries:[headers,native.library({sdk,linkage:"static",files:["lib/libvalue.a"]})]}});
"#),
    );
    let log = run(d, &["build", "--no-daemon", ":zig"], true);
    let exe = log.lines().find_map(|s| s.strip_prefix("//:zig ")).unwrap();
    assert!(Command::new(exe).status().unwrap().success());
}

#[test]
fn audit_follows_selected_dependencies_without_running_or_printing_scripts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "rules/helper.ts",
        r#"import {unsafe as declare} from "anvix/unsafe";
export function report() {
  return declare(({bash}) => {
    const prep = bash.build({name:"prepare",script:"touch ran"});
    return bash.generate({name:"report", after:[prep], out:"result", script:'echo PRIVATE_TEXT > "$ANVIX_OUT"'});
  });
}"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import {report} from "./rules/helper.ts";
import {commandRun,toolBuild} from "anvix/core";
commandRun({name:"show",tool:"cat",args:[report()]});
toolBuild({name:"plain",tool:"bash",args:["-c","touch ran"]});"#,
    );
    write(d, "sub/verify.sh", "touch ran");
    write(
        d,
        "sub/BUILD.ts",
        r#"import {unsafe} from "anvix/unsafe";
unsafe(({bash})=>{
  bash.test({name:"verify",manual:true,file:"verify.sh"});
  bash.run({name:"show",script:"touch ran",env:{TOKEN:"SECRET_VALUE"}});
});"#,
    );
    let output = run(d, &["audit", "--json"], true);
    let expected = serde_json::json!([
        {"label":"//:prepare","rule":"bash.build","file":null},
        {"label":"//:report","rule":"bash.generate","file":null},
        {"label":"//sub:show","rule":"bash.run","file":null},
        {"label":"//sub:verify","rule":"bash.test","file":"verify.sh"}
    ]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).unwrap(),
        expected
    );
    let text = run(d, &["audit", ":show"], true);
    assert!(
        text.contains("//:prepare  bash.build  <inline>")
            && text.contains("//:report  bash.generate")
    );
    assert!(!text.contains("//sub") && !text.contains("PRIVATE_TEXT"));
    assert_eq!(
        run(d, &["audit", "--deny-unsafe", "--json", ":plain"], true).trim(),
        "[]"
    );
    let failed = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["audit", "--deny-unsafe", "--json", "//sub:all"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert_eq!(
        serde_json::from_slice::<Vec<serde_json::Value>>(&failed.stdout).unwrap(),
        expected.as_array().unwrap()[2..]
    );
    assert!(!d.join("ran").exists() && !d.join("sub/ran").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn inspect_elf_size_baselines_and_removed_functions() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, ".gitignore", ".anvix/\n");
    write(
        d,
        "BUILD.ts",
        r#"import {genRule} from "anvix/core";
genRule({name:"app",tool:"cc",srcs:["main.c"],args:["main.c","-o","{out}"],out:"demo"});"#,
    );
    write(
        d,
        "main.c",
        "char big[65536]; int removed(void){return big[0];} int main(void){return removed();}",
    );
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(d)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let before = run(d, &["inspect", ":app", "--size", "--json"], true);
    let value: serde_json::Value = serde_json::from_str(&before).unwrap();
    assert!(value["functions"]["removed"].as_u64().unwrap() > 0);
    assert!(value["sections"][".text"].as_u64().unwrap() > 0);
    assert!(value["sections"][".bss"].is_null());
    write(d, "before.json", &before);
    write(d, "main.c", "int main(void){return 0;}");
    for base in ["main", "before.json", "main"] {
        let output = run(
            d,
            &["inspect", ":app", "--size", "--diff", base, "--json"],
            true,
        );
        let result: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            result["diff"]["functions"]["removed"].as_i64().unwrap(),
            -value["functions"]["removed"].as_i64().unwrap()
        );
    }
    assert!(
        run(d, &["inspect", ":app", "--libs", "--diff", "main"], false).contains("--diff requires")
    );
    assert!(run(d, &["inspect", ":app", "--why-live", "abc,-o"], false).contains("literal"));
    assert!(run(d, &["inspect", ":app", "--why-live", "main"], false).contains("Cargo binary"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn inspect_stripped_cargo_binary() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import {binary} from "anvix/cargo"; binary({name:"app",bin:"demo"});"#,
    );
    write(
        d,
        "Cargo.toml",
        r#"[package]
name="demo"
version="0.1.0"
edition="2024"
[dependencies]
avfixture={path="avfixture"}
[profile.release]
strip=true
"#,
    );
    write(
        d,
        "avfixture/Cargo.toml",
        "[package]\nname='avfixture'\nversion='0.1.0'\nedition='2024'\n",
    );
    write(
        d,
        "avfixture/src/lib.rs",
        r#"#[inline(never)] pub fn greet(){println!("hello");}"#,
    );
    write(d, "src/main.rs", "fn main(){avfixture::greet()}");
    let report = run(d, &["inspect", ":app", "--size", "--json"], true);
    let value: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(value["attribution"], "link-map");
    assert!(value["crates"]["avfixture"].as_u64().unwrap() > 0);
    assert!(value["functions"]["avfixture::greet"].as_u64().unwrap() > 0);
    for _ in 0..2 {
        let report = run(
            d,
            &["inspect", ":app", "--why-live", "avfixture", "--json"],
            true,
        );
        let value: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert!(value["chains"].as_array().unwrap().iter().any(|c| {
            c["symbol"].as_str().unwrap().contains("avfixture::greet")
                && c["references"].to_string().contains("demo::main")
        }));
    }
    assert!(
        run(
            d,
            &["inspect", ":app", "--why-live", "avnosuchfixture"],
            false
        )
        .contains("no LLD retention")
    );
}

#[test]
fn command_paths_expand_inside_arguments_and_environment() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "packaging/icons/My App.ico", "icon");
    for file in ["first", "second", "third"] {
        write(d, file, "");
    }
    write(
        d,
        "probe.rs",
        r#"
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let icon = if cfg!(windows) { r"packaging\icons\My App.ico" } else { "packaging/icons/My App.ico" };
    assert_eq!(args[0], format!("/DICON={icon}"));
    assert_eq!(args[1], "https://example.org/a/b");
    assert_eq!(&args[2..6], &["first","second","third",icon]);
    assert_eq!(std::env::var("ICON").unwrap(), icon);
    assert!(std::path::Path::new(&args[6]).is_file());
    if cfg!(windows) { assert!(args[6..].iter().all(|arg| !arg.contains('/'))); }
    assert_eq!(std::path::Path::new(&args[6]).parent().unwrap().to_str().unwrap(),args[7]);
    let suffix=if cfg!(windows) {r"nested\result"} else {"nested/result"};
    assert!(args[8].ends_with(suffix));
    std::fs::write(&args[8], std::fs::read(icon).unwrap()).unwrap();
}
"#,
    );
    write(
        d,
        "BUILD.ts",
        r#"import { genRule } from "anvix/core";
const probe = genRule({name:"probe",tool:"rustc",srcs:["probe.rs"],args:["{src:0}","-o","{out}"],out:"probe.exe"});
genRule({name:"installer",tool:probe,srcs:["first","second","third","packaging/icons/My App.ico"],
    args:["/DICON={src:3}","https://example.org/a/b","{srcs}","{dep:0}","{depdir:0}","{out}"],
    env:{ICON:"{src:3}"},out:"nested/result"});"#,
    );
    let result = run(d, &["build", ":installer"], true);
    let path = result.trim().split_once(' ').unwrap().1;
    assert_eq!(fs::read_to_string(path).unwrap(), "icon");
}

#[test]
fn windows_zip_rejects_case_collisions_on_cross_builds() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "one", "1");
    write(d, "two", "2");
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
archive({name:"portable",format:"zip",files:{"Demo.dll":"one","DEMO.DLL":"two"}});"#,
    );
    assert!(
        run(
            d,
            &["plan", "--target", "x86_64-pc-windows-msvc", ":portable"],
            false
        )
        .contains("conflicting Windows package paths")
    );
    run(
        d,
        &["plan", "--target", "x86_64-unknown-linux-gnu", ":portable"],
        true,
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires makensis and 7z"]
fn windows_nsis_roundtrip_and_script_invalidation() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(d, "assets with spaces/ci.exe", "original bytes");
    write(
        d,
        "BUILD.ts",
        r#"import {nsis} from "anvix/package";
nsis({name:"setup",script:"installer.nsi",defines:{TITLE:"Demo App"},files:{"Demo App.exe":"assets with spaces/ci.exe"}});"#,
    );
    let script = r#"Unicode true
Name "${TITLE}"
OutFile "${ANVIX_OUT}"
RequestExecutionLevel user
Section
 SetOutPath "$INSTDIR"
 File "${ANVIX_ROOT}\Demo App.exe"
SectionEnd"#;
    write(d, "installer.nsi", script);
    let package = || {
        run(
            d,
            &[
                "package",
                "--target",
                "x86_64-pc-windows-msvc",
                ":setup",
                "--checksums",
                "sha256,blake3",
            ],
            true,
        );
        let file = d.join("dist/setup-x86_64-pc-windows-msvc.exe");
        assert!(file.with_extension("exe.sha256").is_file());
        assert!(file.with_extension("exe.blake3").is_file());
        let out = Command::new("7z")
            .args(["x", "-so"])
            .arg(&file)
            .arg("Demo App.exe")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"original bytes");
        fs::read(file).unwrap()
    };
    let first = package();
    assert_eq!(first, package());
    write(
        d,
        "installer.nsi",
        &script.replace("Name ", "Caption \"Changed\"\nName "),
    );
    assert_ne!(first, package());
}

#[test]
fn package_delta_export() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    write(
        d,
        "BUILD.ts",
        r#"import {archive} from "anvix/package";
import {genRule} from "anvix/core";
archive({name:"builtin",format:"zip",out:"demo.zip",files:{"payload":"data"}});
genRule({name:"custom",package:true,tool:"sh",srcs:["data"],args:["-c","cp data '{out}'"],out:"demo.bin"});"#,
    );
    write(d, "old", "old content");
    write(d, "data", "current content");
    for (target, file, codec) in [
        (":builtin", "demo.zip", "zstd"),
        (":custom", "demo.bin", "bsdiff"),
    ] {
        let args = [
            "package",
            target,
            "--delta-from",
            "old",
            "--delta-algorithm",
            codec,
            "--checksums",
            "sha256,blake3",
            "--out-dir",
            "release",
        ];
        run(d, &args, true);
        run(d, &args, true);
        let patch = format!("release/{file}.{codec}.avdelta");
        let restored = d.join(format!("restored-{file}"));
        anvix_delta::apply(d.join("old"), d.join(&patch), &restored).unwrap();
        assert_eq!(
            fs::read(restored).unwrap(),
            fs::read(d.join("release").join(file)).unwrap()
        );
        assert!(d.join(format!("{patch}.sha256")).exists());
        assert!(d.join(format!("{patch}.blake3")).exists());
    }
    for args in [
        vec!["--delta-from", "old"],
        vec!["--delta-algorithm", "zstd"],
        vec!["--delta-from", "old", "--delta-algorithm", "guess"],
        vec!["--delta-from", "old", "--delta-algorithm", "bsdiff"],
    ] {
        run(d, &[&["package"][..], &args].concat(), false);
    }
    run(
        d,
        &[
            "delta",
            "old",
            "data",
            "--algorithm",
            "zstd",
            "--output",
            "test.avdelta",
        ],
        true,
    );
    anvix_delta::apply(d.join("old"), d.join("test.avdelta"), d.join("result")).unwrap();
    assert_eq!(
        fs::read_to_string(d.join("result")).unwrap(),
        "current content"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn package_signed_updates() -> anyhow::Result<()> {
    use anvix_update::{Version, verify};
    let tmp = tempdir()?;
    let d = tmp.path();
    let openssl = |args: &[&str]| {
        let result = Command::new("openssl")
            .current_dir(d)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    openssl(&["genpkey", "-algorithm", "ED25519", "-out", "test.pem"]);
    openssl(&["pkey", "-in", "test.pem", "-pubout", "-out", "test.pub"]);
    let public = fs::read_to_string(d.join("test.pub"))?;
    write(
        d,
        "BUILD.ts",
        r#"import {genRule} from "anvix/core";
genRule({name:"release",package:true,tool:"sh",srcs:["data"],args:["-c","cp data '{out}'"],out:"demo.bin"});"#,
    );
    let mut bytes: Vec<u8> = (0..512u32)
        .flat_map(|i| *blake3::hash(&i.to_le_bytes()).as_bytes())
        .collect();
    fs::write(d.join("old"), &bytes)?;
    bytes[400] ^= 42;
    fs::write(d.join("data"), &bytes)?;
    let args = [
        "package",
        ":release",
        "--update-app",
        "demo",
        "--update-version",
        "1.1.0",
        "--update-platform",
        "windows-x86_64",
        "--checksums",
        "blake3",
    ];
    let delta = [
        "--delta-from",
        "old",
        "--delta-algorithm",
        "zstd",
        "--delta-from-version",
        "1.0.0",
    ];
    let run_signed = |key: &str, extra: &[&str], ok: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("ANVIX_UPDATE_KEY_FILE", d.join(key))
            .env_remove("ANVIX_CACHE_URL")
            .args(args)
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    run_signed("data", &[], false);
    run_signed("test.pem", &delta[..4], false);
    run_signed("test.pem", &delta[4..], false);
    assert!(!d.join("dist/demo.bin").exists());
    let read = |file: &str| fs::read(d.join("dist").join(file)).unwrap();
    let installed = Version::parse("1.0.0")?;
    let json = "update-windows-x86_64.json";
    let sig = "update-windows-x86_64.json.sig";
    run_signed("test.pem", &[], true);
    let full = verify(
        &public,
        &read(json),
        &read(sig),
        "demo",
        "windows-x86_64",
        &installed,
    )?;
    assert!(full.delta.is_none());
    full.full.verify(&bytes[..])?;
    assert!(!d.join("dist/demo.bin.sha256").exists());
    run_signed("test.pem", &delta, true);
    openssl(&[
        "pkeyutl",
        "-verify",
        "-rawin",
        "-pubin",
        "-inkey",
        "test.pub",
        "-in",
        "dist/update-windows-x86_64.json",
        "-sigfile",
        "dist/update-windows-x86_64.json.sig",
    ]);
    let (body, signature) = (read(json), read(sig));
    let check = |body: &[u8], signature: &[u8]| {
        verify(
            &public,
            body,
            signature,
            "demo",
            "windows-x86_64",
            &installed,
        )
    };
    let release = check(&body, &signature)?;
    let patch = release.delta.as_ref().unwrap();
    assert_eq!(release.select(&installed, None).filename, "demo.bin");
    let base = anvix_update::sha256(fs::File::open(d.join("old"))?)?;
    let selected = release.select(&installed, Some(&base));
    assert_eq!(selected.filename, patch.artifact.filename);
    selected.verify(&read(&selected.filename)[..])?;
    assert!(selected.verify(&bytes[..]).is_err());
    anvix_delta::apply(
        d.join("old"),
        d.join("dist").join(&selected.filename),
        d.join("restored"),
    )?;
    release.full.verify(fs::File::open(d.join("restored"))?)?;
    assert!(
        verify(
            &public,
            &body,
            &signature,
            "other",
            "windows-x86_64",
            &installed
        )
        .is_err()
    );
    assert!(
        verify(
            &public,
            &body,
            &signature,
            "demo",
            "linux-x86_64",
            &installed
        )
        .is_err()
    );
    assert!(
        verify(
            &public,
            &body,
            &signature,
            "demo",
            "windows-x86_64",
            &release.version
        )
        .is_err()
    );
    assert!(check(&body[1..], &signature).is_err());
    assert!(check(&body, &signature[..63]).is_err());
    let mut corrupt = signature.clone();
    corrupt[5] ^= 1;
    assert!(check(&body, &corrupt).is_err());
    run_signed("test.pem", &delta, true);
    assert_eq!(body, read(json));
    assert_eq!(signature, read(sig));
    Ok(())
}
