use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn cli(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .args(args)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DART_SUPPRESS_ANALYTICS", "true")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{args:?}: {text}");
    text
}

#[test]
fn tool_commands_and_snapshots() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("data"), "one").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { commandRun, toolBuild } from "anvix/core";

        const file=toolBuild({name:"copy",tool:"cp",args:["data","{out}"],out:"data"});
        commandRun({name:"print",tool:"cat",args:[file]});
    "#,
    )
    .unwrap();
    assert!(cli(d, &["run"]).contains("one"));
    fs::write(d.join("data"), "two").unwrap();
    assert!(cli(d, &["run"]).contains("two"));
    fs::write(
        d.join("BUILD.ts"),
        r#"import { binary as goBinary } from "anvix/go";
goBinary({name:"bad",pkg:12});"#,
    )
    .unwrap();
    let cmd = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .arg("check")
        .output()
        .unwrap();
    assert!(!cmd.status.success());
    assert!(
        String::from_utf8_lossy(&cmd.stdout).contains("TS2322")
            || String::from_utf8_lossy(&cmd.stderr).contains("TS2322")
    );
}

#[test]
#[ignore = "requires all native SDKs"]
fn native_projects() {
    for (entry, source) in [
        (
            "main.zig",
            r#"pub fn main() void { @import("std").debug.print("native-ok\n", .{}); } test "smoke" {}"#,
        ),
        ("main.dart", r#"void main(){print('native-ok');}"#),
        (
            "Main.java",
            r#"class Main { public static void main(String[] args){System.out.println(new Other().value());} } class Other {String value(){return "native-ok";}}"#,
        ),
        (
            "main.go",
            "package main\nimport \"fmt\"\nfunc main(){fmt.Println(\"native-ok\")}",
        ),
    ] {
        let tmp = tempdir().unwrap();
        let d = tmp.path();
        fs::write(d.join(entry), source).unwrap();
        if entry == "main.go" {
            fs::write(d.join("go.mod"), "module example.test/app\ngo 1.22\n").unwrap();
        }
        eprintln!("Testing {entry}");
        let output = cli(d, &["run"]);
        assert!(output.contains("native-ok"), "{output}");
        if matches!(entry, "main.zig" | "main.go") {
            cli(d, &["test"]);
        }
    }
}

#[test]
#[ignore = "requires .NET 10, Clang and protoc"]
fn mixed_outputs() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("Program.cs"), "System.Console.WriteLine(args[0]);").unwrap();
    fs::write(d.join("Hello.csproj"),r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>"#).unwrap();
    assert!(cli(d, &["run", "--", "native-ok"]).contains("native-ok"));
    fs::write(
        d.join("test.proto"),
        "syntax = \"proto3\"; message T { string s = 1; }",
    )
    .unwrap();
    fs::write(
        d.join("hello.c"),
        "#include <stdio.h>\nint main(void){puts(\"clang-ok\");}",
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { commandTest } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";
import { binary as dotnetBinary } from "anvix/dotnet";
import { descriptor as protoDescriptor } from "anvix/proto";

        dotnetBinary({name:"hello",project:"Hello.csproj"});
        ccBinary({name:"c",clang:true,srcs:["hello.c"]});
        const pb=protoDescriptor({name:"desc",srcs:["test.proto"]});
        commandTest({name:"valid",tool:"test",args:["-s",pb]});
    "#,
    )
    .unwrap();
    assert!(cli(d, &["build", ":hello"]).contains("Hello.dll"));
    assert!(cli(d, &["run", ":hello", "--", "snapshot-ok"]).contains("snapshot-ok"));
    assert!(cli(d, &["run", ":c"]).contains("clang-ok"));
    cli(d, &["test"]);
}

#[test]
#[ignore = "requires npm, pnpm, Node, Bun, Deno, Python, Perl, Bash and Tcl"]
fn scripts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("main.ts"),
        "const value: string = 'typed-ok'; console.log(value);",
    )
    .unwrap();
    for manager in ["npm", "pnpm", "bun", "deno"] {
        let (file, key) = if manager == "deno" {
            ("deno.json", "tasks")
        } else {
            ("package.json", "scripts")
        };
        let data = serde_json::json!({key:{"start":"node main.ts","test":"node main.ts","build":"node main.ts"}});
        if manager == "pnpm" {
            fs::write(d.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'").unwrap();
        }
        if manager == "bun" {
            fs::remove_file(d.join("pnpm-lock.yaml")).unwrap();
            fs::write(d.join("bun.lock"), "").unwrap();
        }
        fs::write(d.join(file), data.to_string()).unwrap();
        eprintln!("Testing {manager}");
        let plan = cli(d, &["plan"]);
        assert!(plan.contains(&format!("\"tool\": \"{manager}\"")), "{plan}");
        for op in ["run", "build", "test"] {
            assert!(cli(d, &[op]).contains("typed-ok"));
        }
    }
    fs::write(
        d.join("BUILD.ts"),
        r#"import { scriptTest } from "anvix/scripts";

        for (const runtime of ["bun","deno","node"] as const)
          scriptTest({name:runtime,runtime,entry:"main.ts"});
        scriptTest({name:"tcl",runtime:"tclsh",entry:"main.tcl"});
        scriptTest({name:"perl",runtime:"perl",entry:"main.pl"});
        scriptTest({name:"bash",runtime:"bash",entry:"main.sh"});
        scriptTest({name:"python",runtime:"python3",entry:"main.py"});
    "#,
    )
    .unwrap();
    for (file, src) in [
        ("main.tcl", "puts ok"),
        ("main.pl", "print 'ok';"),
        ("main.sh", "echo ok"),
        ("main.py", "print('ok')"),
    ] {
        fs::write(d.join(file), src).unwrap();
    }
    assert_eq!(cli(d, &["test"]).matches("PASS //:").count(), 7);
}

#[test]
fn cargo_consumes_generated_sdk_environment() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='consumer'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(d.join("src/main.rs"),r#"
fn main() { println!("{}", include_str!(env!("SDK_INPUT"))); }
#[test] fn check_sdk() {
    assert_eq!(std::fs::read_to_string(std::env::var("SDK_INPUT").unwrap()).unwrap(), "native-data");
}
"#).unwrap();
    fs::write(d.join("input"), "native-data").unwrap();
    fs::write(d.join("BUILD.ts"),r#"import { commandTest, commandRun, genRule } from "anvix/core";
import { binary as cargoBinary, test as cargoTest } from "anvix/cargo";

        const sdk = genRule({name:"sdk",tool:"cp",srcs:["input"],args:["{src:0}","{out}"],out:"sdk/input"});
        const env = {SDK_INPUT:"{depdir:0}/input"};
        cargoBinary({name:"consumer",deps:[sdk],env});
        cargoTest({name:"check",deps:[sdk],env});
        commandTest({name:"direct",tool:"printenv",deps:[sdk],env,args:["SDK_INPUT"]});
        import {host} from "anvix/platform";
        commandRun({name:"host",tool:"echo",args:[host.os,host.arch]});
    "#).unwrap();
    cli(d, &["build", ":sdk"]);
    let output = cli(d, &["run", "--debug", ":consumer"]);
    assert!(
        output.contains("native-data") && output.contains("HIT  //:sdk"),
        "{output}"
    );
    let tests = cli(d, &["test", "--debug"]);
    assert!(tests.contains("PASS //:check") && tests.contains("PASS //:direct"));
    assert!(cli(d, &["run", ":host"]).contains(std::env::consts::ARCH));
}

#[test]
#[ignore = "requires npm and Node"]
fn npm_workspace_cache_restoration_invalidation_and_services() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("package.json"),
        r#"{"private":true,"workspaces":["pkg/*"]}"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { jsWorkspace } from "anvix/workspace";
const ws = jsWorkspace();
        const build = ws.task("build", {
            inputs:["src/**"], outputs:["dist/**","!dist/scratch/**"], env:["MODE"],
        });
        build.dependsOn(build.upstream());
        ws.task("test", {deps:[build]});
        ws.service("dev", {deps:[build.upstream()]});
    "#,
    )
    .unwrap();
    for name in ["ui", "web"] {
        let dir = d.join("pkg").join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        let src = if name == "ui" {
            "src/data"
        } else {
            "../ui/dist/out"
        };
        fs::write(dir.join("src/data"), "one").unwrap();
        let deps = if name == "web" {
            serde_json::json!({"ui":"*"})
        } else {
            serde_json::json!({})
        };
        let build =
            format!("mkdir -p dist/scratch && cat {src} > dist/out && touch dist/scratch/tmp");
        let dev = if name == "web" {
            "while [ ! -f ../ui/ready ]; do sleep .05; done; echo both-started"
        } else {
            "touch ready; sleep 3"
        };
        fs::write(dir.join("package.json"),serde_json::json!({"name":name,"dependencies":deps,"scripts":{"build":build,"test":"test -f dist/out","dev":dev}}).to_string()).unwrap();
    }
    let build = || cli(d, &["build", "--filter", "web"]);
    let first = build();
    assert!(
        first.contains("RUN  //pkg/ui:build") && first.contains("RUN  //pkg/web:build"),
        "{first}"
    );
    let output = d.join("pkg/web/dist/out");
    fs::remove_dir_all(d.join("pkg/web/dist")).unwrap();
    assert!(build().contains("RESTORE  //pkg/web:build"));
    assert!(!d.join("pkg/web/dist/scratch/tmp").exists());
    assert_eq!(fs::read_to_string(&output).unwrap(), "one");
    fs::write(&output, "damaged").unwrap();
    assert!(build().contains("HIT  //pkg/web:build"));
    assert_eq!(fs::read_to_string(&output).unwrap(), "one");
    fs::write(d.join("pkg/ui/src/data"), "two").unwrap();
    assert!(build().contains("RUN  //pkg/web:build"));
    assert_eq!(fs::read_to_string(output).unwrap(), "two");
    fs::write(d.join("package-lock.json"), "{}").unwrap();
    assert!(build().contains("RUN  //pkg/ui:build"));
    let changed = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["build", "--filter", "web"])
        .env("MODE", "new")
        .output()
        .unwrap();
    assert!(
        changed.status.success()
            && String::from_utf8_lossy(&changed.stderr).contains("RUN  //pkg/web:build")
    );
    cli(d, &["test"]);
    assert!(cli(d, &["test"]).contains("HIT  //pkg/web:test"));
    assert!(cli(d, &["run", "dev"]).contains("both-started"));
    cli(d, &["daemon", "stop"]);
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[ignore = "requires Zig, cargo-zigbuild and readelf"]
fn zig_glibc_target_is_shared_by_c_cpp_and_rust() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='rsprobe'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(d.join("src/main.rs"), r#"fn main(){println!("42");}"#).unwrap();
    fs::write(
        d.join("probe.c"),
        "#include <stdio.h>\nint main(void){puts(\"42\");}",
    )
    .unwrap();
    fs::write(
        d.join("probe.cpp"),
        "#include <iostream>\nint main(){std::cout << 42;}",
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {binary} from "anvix/cc";
import {rust} from "anvix/rust";
binary({ name: "cprobe", srcs: ["probe.c"] });
binary({ name: "cppprobe", srcs: ["probe.cpp"] });
rust.binary({ name: "rsprobe" });"#,
    )
    .unwrap();
    let log = cli(
        d,
        &[
            "build",
            "--no-daemon",
            "--target",
            "x86_64-unknown-linux-gnu",
            "--zig",
            "--glibc",
            "2.28",
            ":cprobe",
            ":cppprobe",
            ":rsprobe",
        ],
    );
    for label in ["//:cprobe ", "//:cppprobe ", "//:rsprobe "] {
        let file = log
            .lines()
            .find_map(|s| s.strip_prefix(label))
            .unwrap_or_else(|| panic!("{log}"));
        let elf = Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["--version-info", file])
            .output()
            .unwrap();
        assert!(elf.status.success());
        let versions = String::from_utf8(elf.stdout).unwrap();
        let max = versions
            .lines()
            .filter(|s| !s.contains("Flags: WEAK"))
            .filter_map(|s| s.split_once("Name: GLIBC_2."))
            .filter_map(|(_, v)| v.split([' ', '.']).next()?.parse::<u32>().ok())
            .max()
            .unwrap();
        assert!(max <= 28, "{label} requires glibc 2.{max}");
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[ignore = "requires Zig, cargo-zigbuild and patchelf"]
fn zig_provider_links_and_stages_mixed_language_libraries() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='mixed'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(
        d.join("src/main.rs"),
        r#"unsafe extern "C" {fn answer()->i32;}
fn main(){println!("{}",unsafe{answer()});}"#,
    )
    .unwrap();
    fs::write(d.join("number.c"), "int number(void){return 42;}").unwrap();
    fs::write(
        d.join("answer.cpp"),
        r#"#include <string>
extern "C" int number();
extern "C" int answer(){return std::stoi(std::to_string(number()));}"#,
    )
    .unwrap();
    let script = r#"import {zig} from "anvix/zig";
import * as cc from "anvix/cc";
import {rust} from "anvix/rust";
import {app} from "anvix/package";
const linux=zig.toolchain({target:"x86_64-unknown-linux-gnu",glibc:"2.28"});
const lib=cc.shared({name:"native",srcs:["number.c","answer.cpp"],toolchain:linux});
const binary=rust.binary({name:"mixed",toolchain:linux,deps:[lib]});
app({name:"package",binary,executable:"mixed",linux:{maxGlibc:linux.glibc,
  libraries:{strict:false,bundle:{native:{sdk:lib,directory:".",patterns:["libnative.so"],required:true}}}
}});"#;
    fs::write(d.join("BUILD.ts"), script).unwrap();
    let log = cli(d, &["build", "--no-daemon", ":package"]);
    let marker = log
        .lines()
        .find_map(|s| s.strip_prefix("//:package "))
        .unwrap();
    let root = Path::new(marker).parent().unwrap();
    assert!(root.join("lib/libnative.so").is_file());
    let out = Command::new(root.join("bin/mixed"))
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"42\n");
}
