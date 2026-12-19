use std::{fs, process::Command};

#[test]
fn tyle_check_compiles_without_running_and_rejects_invalid_types() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("demo.tyl");
    let check = |src: &str| {
        fs::write(&file, src).unwrap();
        Command::new(env!("CARGO_BIN_EXE_anvix"))
            .args(["tyle", "check"])
            .arg(&file)
            .output()
            .unwrap()
    };
    let valid = check("pub fn answer() -> i64 { return 42; }");
    assert!(valid.status.success(), "{valid:?}");
    assert!(check("fn main() -> i64 { return 1 / 0; }").status.success());
    let invalid = check("fn main() -> i64 { return true; }");
    assert!(!invalid.status.success());
    let error = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        error.contains("demo.tyl") && error.contains("E2"),
        "{error}"
    );
}

fn cli(dir: &std::path::Path, args: &[&str], success: bool) -> String {
    frontend(dir, args, success, None)
}

fn frontend(dir: &std::path::Path, args: &[&str], success: bool, language: Option<&str>) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anvix"));
    cmd.env_remove("ANVIX_FRONTEND")
        .env_remove("ANVIX_TYLE_PROFILE");
    if let Some(language) = language {
        cmd.env("ANVIX_FRONTEND", language);
    }
    let output = cmd
        .current_dir(dir)
        .args(args)
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{args:?}: {err}");
    if success {
        String::from_utf8(output.stdout).unwrap()
    } else {
        err.into_owned()
    }
}

#[test]
fn build_entry_is_checked_before_evaluation_and_errors_use_original_positions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let sdk = cli(dir, &["tyle", "sdk", "--lsp"], true);
    let opts: serde_json::Value = serde_json::from_str(&sdk).unwrap();
    assert!(
        opts["preludes"]["BUILD.tyl"]
            .as_str()
            .unwrap()
            .contains("enum Rule")
    );
    fs::write(&script, "pub fn build() -> i64 { 0 }").unwrap();
    assert!(cli(dir, &["check"], false).contains("expected pub fn build"));
    fs::write(
        &script,
        "pub fn build(ctx: BuildContext) -> Vec<Rule> {\n return true;\n}",
    )
    .unwrap();
    assert!(cli(dir, &["check"], false).contains("BUILD.tyl:2:"));
    fs::write(
        &script,
        "pub fn build(ctx: BuildContext) -> Vec<Rule> { let x=1/0; return Vec<Rule>(); }",
    )
    .unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    cli(dir, &["check"], false);
}

#[cfg(unix)]
#[test]
fn tyle_package_reuses_artifacts_runs_tests_and_exports_checksums() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let src = include_str!("../../../examples/tyle/BUILD.tyl");
    fs::write(&script, src).unwrap();
    cli(dir, &["test", ":same"], true);
    let build = || cli(dir, &["build", ":portable"], true);
    let first = build();
    assert_eq!(first, build());
    let get = |s: &str| fs::read_to_string(s.trim().split_once(' ').unwrap().1).unwrap();
    assert!(get(&first).ends_with(" release\n"));
    fs::write(&script, src.replace("release\";", "changed\";")).unwrap();
    assert!(get(&build()).ends_with(" changed\n"));
    cli(dir, &["package", "--out-dir", "out", ":portable"], true);
    assert!(dir.join("out/portable.txt.sha256").is_file());
    assert!(
        fs::read_to_string(dir.join("out/portable.txt"))
            .unwrap()
            .ends_with(" changed\n")
    );
}

#[cfg(unix)]
#[test]
fn typescript_and_tyle_share_packages_and_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("pkg")).unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import {alias,genRule} from "anvix/core";
genRule({name:"input",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"input"});
alias({name:"result",actual:"//pkg:copy"});"#,
    )
    .unwrap();
    fs::write(dir.join("data"), "mixed").unwrap();
    fs::write(
        dir.join("pkg/BUILD.tyl"),
        r#"pub fn build(ctx: BuildContext) -> Vec<Rule> {
        let alias = Rule::Alias { name:"in", actual:"//:input" };
        let copy = gen_rule("copy", "cp", "out", Vec<Arg>(input(artifact(":in")), output_arg()));
        return Vec<Rule>(alias, copy.rule);
    }"#,
    )
    .unwrap();
    assert!(cli(dir, &["query", "//..."], true).contains("//pkg:copy"));
    let result = cli(dir, &["build", ":result"], true);
    assert_eq!(
        fs::read_to_string(result.trim().split_once(' ').unwrap().1).unwrap(),
        "mixed"
    );
}

#[test]
fn explicit_tyle_build_takes_precedence_over_cargo_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("Cargo.toml"), "invalid manifest").unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"pub fn build(ctx: BuildContext) -> Vec<Rule> {
        return Vec<Rule>(Rule::WriteFile {name:"platform",out:"target.txt",content:ctx.target});
    }"#,
    )
    .unwrap();
    assert!(cli(dir, &["query"], true).contains("//:platform"));
}

#[test]
fn tyle_archive_packages_generated_files_and_checks_the_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("BUILD.tyl");
    let src = r#"pub fn build(ctx: BuildContext) -> Vec<Rule> {
        let info = Rule::WriteFile {name:"info", out:"info.txt", content:ctx.target_arch};
        let file = ArchiveFile {path:"docs/info.txt", source:":info"};
        let pkg = Rule::Archive {name:"pkg", out:"sdk.zip", format:ArchiveFormat::Zip,
            files:Vec<ArchiveFile>(file), tree:Option<str>::None,
            tree_prefix:Option<str>::None, prefix:Option<str>::None};
        return Vec<Rule>(info, pkg);
    }"#;
    fs::write(&path, src).unwrap();
    cli(dir, &["package", "--out-dir", "out", ":pkg"], true);
    assert!(dir.join("out/sdk.zip.sha256").is_file());
    let mut zip = zip::ZipArchive::new(fs::File::open(dir.join("out/sdk.zip")).unwrap()).unwrap();
    let file = zip.by_name("docs/info.txt").unwrap();
    assert_eq!(
        std::io::read_to_string(file).unwrap(),
        anvix_runtime::host_triple().split('-').next().unwrap()
    );
    fs::write(&path, src.replace("(file)", "(file, file)")).unwrap();
    assert!(cli(dir, &["check"], false).contains("duplicate archive path"));
    fs::write(&path, src.replace("sdk.zip", "sdk.tar.gz")).unwrap();
    assert!(cli(dir, &["check"], false).contains("expected a .zip"));
    fs::write(&path, src.replace("ArchiveFormat::Zip", "true")).unwrap();
    assert!(cli(dir, &["tyle", "check", "BUILD.tyl"], false).contains("BUILD.tyl:"));
}

#[test]
#[cfg(target_os = "linux")]
fn tyle_release_selects_the_target_executable_from_a_typescript_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("release")).unwrap();
    fs::write(
        dir.join("release/BUILD.tyl"),
        include_str!("../../../release/BUILD.tyl"),
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import {genRule} from "anvix/core";
genRule({name:"dist", tool:"cp", args:["a","{out}"], out:"dist/anvix"});"#,
    )
    .unwrap();
    for (target, binary) in [
        ("x86_64-pc-windows-gnu", "anvix.exe"),
        ("aarch64-apple-darwin", "anvix"),
    ] {
        let plan: serde_json::Value = serde_json::from_str(&cli(
            dir,
            &["plan", "--target", target, "//release:archive"],
            true,
        ))
        .unwrap();
        let node = &plan["nodes"]["//release:archive"];
        assert_eq!(node["out"], format!("anvix-{target}.tar.gz"));
        assert_eq!(node["srcs"], serde_json::json!(["//:dist", "//:dist"]));
        let layout: serde_json::Value =
            serde_json::from_str(node["args"][0].as_str().unwrap()).unwrap();
        assert_eq!(layout["paths"][0], binary);
    }
}

#[test]
fn dual_frontends_select_one_checked_entry_and_isolate_the_daemon_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let ts = dir.join("BUILD.ts");
    let tyl = dir.join("BUILD.tyl");
    fs::write(
        &ts,
        r#"import {genRule} from "anvix/core";
genRule({name:"item", tool:"cp", args:["{src:0}","{out}"], srcs:["data"], out:"item"});"#,
    )
    .unwrap();
    fs::write(dir.join("data"), "ts").unwrap();
    fs::write(
        &tyl,
        r#"pub fn build(ctx: BuildContext) -> Vec<Rule> {
        Vec<Rule>(Rule::WriteFile {name:"item",out:"item",content:"tyle"})
    }"#,
    )
    .unwrap();
    let build = |lang| {
        let result = frontend(dir, &["build", ":item"], true, lang);
        fs::read_to_string(result.trim().split_once(' ').unwrap().1).unwrap()
    };
    assert_eq!(build(None), "ts");
    assert_eq!(build(Some("tyle")), "tyle");
    assert_eq!(build(Some("ts")), "ts");
    assert!(frontend(dir, &["check"], false, Some("bad")).contains("ANVIX_FRONTEND"));
    fs::write(&tyl, "invalid").unwrap();
    assert!(frontend(dir, &["check"], false, Some("tyle")).contains("BUILD.tyl"));
    cli(dir, &["check"], true);
    fs::remove_file(ts).unwrap();
    assert!(cli(dir, &["check"], false).contains("BUILD.tyl"));
}

#[test]
fn embedded_rule_tests_report_false_and_traps_and_filter_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    Vec<Rule>(Rule::RuleTest { name:"cases" })
}
#[test] fn success() -> bool { true }
#[test] fn negative() -> bool { false }
#[test] fn trapped() -> bool { 1 / 0 == 0 }
"#,
    )
    .unwrap();
    let err = cli(dir, &["test", ":cases"], false);
    assert!(err.contains("negative") && err.contains("trapped"), "{err}");
    let ok = cli(dir, &["test", "-t", "^success$", ":cases"], true);
    assert!(ok.contains("PASS success") && !ok.contains("negative"));
}

#[test]
fn plans_large_generated_tyle_build_graphs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let build = dir.join("BUILD.tyl");
    for (body, count) in [
        (
            r#"let mut rules = Vec<Rule>();
            for i in 0..1000 { rules = rules.push(rule(i)); }
            return rules;"#,
            1000,
        ),
        (r#"return (0..40000).map(rule).collect();"#, 40_000),
    ] {
        fs::write(
            &build,
            format!(
                r#"
fn rule(i: i64) -> Rule {{
    let name = "r${{i}}";
    Rule::WriteFile {{ name:name, out:name, content:"generated" }}
}}
pub fn build(ctx: BuildContext) -> Vec<Rule> {{ {body} }}
"#
            ),
        )
        .unwrap();
        let plan: serde_json::Value =
            serde_json::from_str(&cli(dir, &["plan", "//..."], true)).unwrap();
        let nodes = plan["nodes"].as_object().unwrap();
        assert_eq!(nodes.len(), count);
        assert_eq!(
            nodes[&format!("//:r{}", count - 1)]["out"],
            format!("r{}", count - 1)
        );
    }
}

#[test]
fn typed_builders_rebuild_options_for_40000_rules_at_the_default_heap_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("input"), "content").unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
for (let i = 0; i < 40000; i++) {
    const name = "r" + i;
    genRule({ name, tool: "cp", args: ["{src:0}", "{out}"], srcs: ["input"], out: name });
}
"#,
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"fn make_rule(i: i64) -> Rule {
    let name = "r${i}";
    gen_rule_with(name, "cp", name, Vec<Arg>(arg("{src:0}"), output_arg()),
        gen_options().with_inputs(inputs().with_sources(Vec<str>("input")))).rule
}
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    return (0..40000).map(make_rule).collect();
}
"#,
    )
    .unwrap();
    let ts = frontend(dir, &["plan", "//..."], true, Some("ts"));
    let tyle = frontend(dir, &["plan", "//..."], true, Some("tyle"));
    assert!(
        ts == tyle,
        "the 40,000-target plans differ between TS and Tyle"
    );
    let plan: serde_json::Value = serde_json::from_str(&tyle).unwrap();
    assert_eq!(plan["nodes"].as_object().unwrap().len(), 40_000);
    fs::write(
        dir.join("BUILD.tyl"),
        r#"fn make_rule(i: i64) -> Rule {
    let name = "r${i}";
    gen_rule(name, "cp", name, [arg("{src:0}"), output_arg()],
        options: .{ inputs: .{ sources: ["input"] } }).rule
}
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    return (0..40000).map(make_rule).collect();
}
"#,
    )
    .unwrap();
    let defaults = frontend(dir, &["plan", "//..."], true, Some("tyle"));
    assert!(
        ts == defaults,
        "the default-field SDK changes the build plan"
    );
}

#[test]
fn native_tyle_profile_is_opt_in_and_exported_in_trace() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"
fn rule(i: i64) -> Rule {
    let name = "r${i}";
    Rule::WriteFile { name:name, out:name, content:"generated" }
}
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    return (0..40000).map(rule).collect();
}
"#,
    )
    .unwrap();
    let run = |profile: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env_remove("ANVIX_CACHE_URL")
            .env("ANVIX_TRACE", "1")
            .env("ANVIX_TYLE_PROFILE", profile)
            .args(["plan", "//..."])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let trace = || -> serde_json::Value {
        serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap()
    };
    let unprofiled = run("0");
    assert!(
        trace()["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["cat"] != "tyle-profile")
    );
    assert_eq!(unprofiled, run("1"));
    let profile = trace()["traceEvents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["cat"] == "tyle-profile")
        .unwrap()["args"]["tyle_profile"]
        .clone();
    for field in [
        "vm_execution_ns",
        "rule_binding_ns",
        "heap_growths",
        "heap_growth_bytes",
        "heap_growth_ns",
    ] {
        assert!(profile[field].as_u64().unwrap() > 0, "{field}: {profile}");
    }
    assert!(cli(dir, &["trace", "show"], true).contains("heap grew"));
}

#[test]
fn local_rule_modules_share_sdk_types_and_report_source_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("rules/message")).unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "local/rules/message" as messages;
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    Vec<Rule>(messages::message(ctx))
}
"#,
    )
    .unwrap();
    let rule = dir.join("rules/message/format.tyl");
    fs::write(
        &rule,
        r#"import "anvix";
pub fn message(ctx: anvix::BuildContext) -> anvix::Rule {
    anvix::Rule::WriteFile { name:"message", out:"message.txt", content:ctx.target_os }
}
"#,
    )
    .unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    let artifact = cli(dir, &["build", ":message"], true);
    assert_eq!(
        fs::read_to_string(artifact.trim().split_once(' ').unwrap().1).unwrap(),
        anvix_runtime::target_parts(&anvix_runtime::host_triple()).0
    );
    fs::write(
        &rule,
        "pub fn broken() -> i64 {
 return false;
}
",
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "local/rules/message";
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let x = message::broken();
    Vec<Rule>()
}
"#,
    )
    .unwrap();
    let err = cli(dir, &["tyle", "check", "BUILD.tyl"], false);
    assert!(err.contains("format.tyl:2:"), "{err}");
}

#[cfg(target_os = "linux")]
#[test]
fn daemon_reanalyzes_transitive_module_edits_and_directory_membership() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("rules")).unwrap();
    fs::create_dir_all(dir.join("values")).unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "local/rules";
pub fn build(ctx: BuildContext) -> Vec<Rule> { Vec<Rule>(rules::message()) }
"#,
    )
    .unwrap();
    fs::write(
        dir.join("rules/message.tyl"),
        r#"import "anvix";
import "local/values";
pub fn message() -> anvix::Rule {
    anvix::Rule::WriteFile { name:"message", out:"message.txt", content:values::value() }
}
"#,
    )
    .unwrap();
    let content = dir.join("values/value.tyl");
    let write = |value: &str| {
        fs::write(
            &content,
            format!(r#"pub fn value() -> str {{ "{value}" }}"#),
        )
        .unwrap()
    };
    write("one");
    let build = || {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env("ANVIX_TRACE", "1")
            .env_remove("ANVIX_CACHE_URL")
            .args(["build", "--daemon", ":message"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let artifact = String::from_utf8(result.stdout).unwrap();
        fs::read_to_string(artifact.trim().split_once(' ').unwrap().1).unwrap()
    };
    let traced = |name: &str| {
        let trace: serde_json::Value =
            serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap();
        trace["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == name)
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(build(), "one");
    let status = || cli(dir, &["daemon", "status"], true);
    let pid = status();
    assert!(pid.starts_with("running"));
    assert_eq!(build(), "one");
    assert!(traced("graph reuse"));
    write("two");
    assert_eq!(build(), "two");
    assert!(traced("graph analysis"));
    assert!(traced("reuse imported syntax"));
    let duplicate = dir.join("values/new.tyl");
    fs::write(&duplicate, "pub fn value() -> str { \"duplicate\" }").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .env("ANVIX_TRACE", "1")
        .env_remove("ANVIX_CACHE_URL")
        .args(["build", "--daemon", ":message"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && error.contains("duplicate declaration"),
        "{error}"
    );
    fs::remove_file(duplicate).unwrap();
    assert_eq!(build(), "two");
    assert_eq!(cli(dir, &["daemon", "status"], true), pid);
    cli(dir, &["daemon", "stop"], true);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn tyle_sdk_cargo_and_linux_packaging_share_the_action_graph() {
    if !Command::new("dpkg-deb")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='probe'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        r#"fn main(){println!("probe");} #[test] fn works(){}"#,
    )
    .unwrap();
    fs::write(dir.join("build.rs"), r#"fn main(){assert_eq!(std::env::var("SDK_PROBE").unwrap(),"configured"); assert!(std::path::Path::new(&std::env::var("SDK_HEADER").unwrap()).is_file());}"#).unwrap();
    fs::write(dir.join("BUILD.tyl"), r#"
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let env = Vec<EnvVar>(EnvVar {key:"SDK_PROBE", value:"configured"});
    let sdk = gen_rule_with("native", "sh", "sdk/.ready", Vec<Arg>(
        arg("-c"), arg("tree=$(dirname \"$1\"); mkdir -p \"$tree/include\"; printf '%s' \"$SDK_PROBE\" > \"$tree/include/demo.h\"; touch \"$1\""),
        arg("sdk"), output_arg()
    ), gen_options().with_inputs(inputs().with_env(env)).with_publish(Vec<str>("include")));
    let marker = write_file("manifest", "manifest.txt", "manifest");
    let configs = inputs().with_deps(Vec<Artifact>(marker.artifact, sdk.artifact)).with_env(env)
        .with_paths(Vec<PathEnv>(paths_env("SDK_HEADER", Vec<Artifact>(sdk.artifact), "/include/demo.h")));
    let player = cargo_binary("player", "probe", "probe",
        options: .{ inputs: configs, builder: .Cargo, freshness: .Some(.DepInfo) });
    let test = cargo_test("check", "probe", config: configs);
    let runtime = linux_app("runtime", player.artifact, "probe", options: .{ strict: false });
    let portable = archive_tree("archive", "probe.tar.gz", ArchiveFormat::TarGz,
        runtime.artifact, layout: .{ prefix: .Some("probe") });
    let meta = DebMetadata { package: "probe", version: "0.1.0", maintainer: "Probe",
        description: "SDK integration probe", depends: ["libc6"] };
    let installer = deb_tree("deb", "probe.deb", runtime.artifact, meta,
        layout: .{ tree_prefix: .Some("opt/probe") });
    let run = command_run_with("run-probe", "sh",
        Vec<Arg>(arg("-c"), arg("test \"$SDK_PROBE\" = configured && test -f \"$SDK_HEADER\"")), configs);
    Vec<Rule>(sdk.rule,marker.rule,player.rule,test,runtime.rule,portable.rule,installer.rule,run)
}
"#).unwrap();
    cli(dir, &["test", ":check"], true);
    cli(dir, &["run", "--no-daemon", ":run-probe"], true);
    cli(
        dir,
        &["package", "--out-dir", "dist", ":archive", ":deb"],
        true,
    );
    let file = fs::File::open(dir.join("dist/probe.tar.gz")).unwrap();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    assert!(
        tar.entries()
            .unwrap()
            .any(|entry| entry.unwrap().path().unwrap() == std::path::Path::new("probe/bin/probe"))
    );
    let output = Command::new("dpkg-deb")
        .args(["-c"])
        .arg(dir.join("dist/probe.deb"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("./opt/probe/bin/probe"));
    assert!(dir.join("dist/probe.deb.sha256").is_file());
}

#[test]
fn typed_artifact_arguments_reject_raw_labels_and_missing_environment_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let file = dir.join("BUILD.tyl");
    fs::write(
        &file,
        r#"pub fn build(ctx: BuildContext)->Vec<Rule> {
        Vec<Rule>(command_run("run", "cat", Vec<Arg>(input(":data"))))
    }"#,
    )
    .unwrap();
    assert!(cli(dir, &["tyle", "check", "BUILD.tyl"], false).contains("BUILD.tyl:"));
    fs::write(&file, r#"pub fn build(ctx: BuildContext)->Vec<Rule> {
        let data = write_file("data", "data.txt", "sample");
        let config = inputs().with_paths(Vec<PathEnv>(paths_env("PATH_TO_DATA", Vec<Artifact>(data.artifact), "")));
        Vec<Rule>(data.rule, command_run_with("run", "cat", Vec<Arg>(), config))
    }"#).unwrap();
    assert!(cli(dir, &["plan", ":run"], false).contains("references undeclared artifact :data"));
}
