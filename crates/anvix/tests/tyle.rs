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
fn sdk_imports_are_explicit_and_rust_binary_requires_a_named_target() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let source = r#"import "anvix/core";
import "anvix/rust" as cargo;
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    [cargo::binary(.{ name: "app", locked: true }).rule]
}"#;
    fs::write(&script, source).unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    for invalid in [
        source.replace("core::BuildContext", "BuildContext"),
        source.replace(r#"import "anvix/rust" as cargo;"#, ""),
        source.replace(r#"name: "app", "#, ""),
        source.replace(
            r#".{ name: "app", locked: true }"#,
            r#""app", .{ locked: true }"#,
        ),
    ] {
        fs::write(&script, invalid).unwrap();
        assert!(cli(dir, &["tyle", "check", "BUILD.tyl"], false).contains("BUILD.tyl:"));
    }
}

#[test]
fn build_entry_is_checked_before_evaluation_and_errors_use_original_positions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let sdk = cli(dir, &["tyle", "sdk", "--lsp"], true);
    let opts: serde_json::Value = serde_json::from_str(&sdk).unwrap();
    assert!(opts.get("preludes").is_none());
    assert!(
        opts["projectPrelude"]["modules"]["anvix/core"]
            .as_str()
            .unwrap()
            .contains("enum Rule")
    );
    fs::write(&script, "pub fn build() -> i64 { 0 }").unwrap();
    assert!(cli(dir, &["check"], false).contains("expected pub fn build"));
    fs::write(
        &script,
        "import \"anvix/core\"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {\n return true;\n}",
    )
    .unwrap();
    assert!(cli(dir, &["check"], false).contains("BUILD.tyl:2:"));
    fs::write(
        &script,
        "import \"anvix/core\"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> { let x=1/0; return Vec<core::Rule>(); }",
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
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let alias = core::Rule::Alias { name:"in", actual:"//:input" };
        let copy = core::gen_rule("copy", "cp", "out", Vec<core::Arg>(core::input(core::artifact(":in")), core::output_arg()));
        return Vec<core::Rule>(alias, copy.rule);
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
fn tyle_select_remains_callable_as_a_build_helper() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; fn select(flag: bool, yes: str, no: str) -> str {
            if flag { return yes; }
            no
        }
        pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
            let target = select(ctx.cross, "cross", "native");
            Vec<core::Rule>(core::Rule::WriteFile {name:target, out:"mode.txt", content:ctx.target})
        }"#,
    )
    .unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    assert!(cli(dir, &["query"], true).contains("//:native"));
}

#[test]
fn explicit_tyle_build_takes_precedence_over_cargo_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("Cargo.toml"), "invalid manifest").unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        return Vec<core::Rule>(core::Rule::WriteFile {name:"platform",out:"target.txt",content:ctx.target});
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
    let src = r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let info = core::Rule::WriteFile {name:"info", out:"info.txt", content:ctx.target_arch};
        let file = core::ArchiveFile {path:"docs/info.txt", source:":info"};
        let pkg = core::Rule::Archive {name:"pkg", out:"sdk.zip", format:core::ArchiveFormat::Zip,
            files:Vec<core::ArchiveFile>(file), tree:Option<str>::None,
            tree_prefix:Option<str>::None, prefix:Option<str>::None};
        return Vec<core::Rule>(info, pkg);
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
    fs::write(&path, src.replace("core::ArchiveFormat::Zip", "true")).unwrap();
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
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        Vec<core::Rule>(core::Rule::WriteFile {name:"item",out:"item",content:"tyle"})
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
    // Keep the worker environment fixed while switching graph keys.
    for (args, expected) in [
        (vec!["build", ":item", "--frontend", "tyle"], "tyle"),
        (vec!["--fe", "ts", "build", ":item"], "ts"),
        (vec!["build", "--fe=tyle", ":item"], "tyle"),
    ] {
        let result = frontend(dir, &args, true, Some("ts"));
        assert_eq!(
            fs::read_to_string(result.trim().split_once(' ').unwrap().1).unwrap(),
            expected
        );
    }
    assert_eq!(build(Some("ts")), "ts");
    assert!(frontend(dir, &["check"], false, Some("bad")).contains("ANVIX_FRONTEND"));
    fs::write(&tyl, "invalid").unwrap();
    assert!(
        frontend(dir, &["--frontend", "tyle", "check"], false, Some("ts")).contains("BUILD.tyl")
    );
    frontend(dir, &["check", "--frontend=ts"], true, Some("tyle"));
    assert!(frontend(dir, &["check"], false, Some("tyle")).contains("BUILD.tyl"));
    cli(dir, &["check"], true);
    fs::remove_file(ts).unwrap();
    assert!(cli(dir, &["check", "--frontend", "ts"], false).contains("BUILD.tyl"));
    assert!(cli(dir, &["check"], false).contains("BUILD.tyl"));
}

#[test]
fn embedded_rule_tests_report_false_and_traps_and_filter_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    Vec<core::Rule>(core::Rule::RuleTest { name:"cases" })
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
            r#"let mut rules = Vec<core::Rule>();
            for i in 0..1000 { rules = rules.push(rule(i)); }
            return rules;"#,
            1000,
        ),
        (r#"return (0..40000).map(rule).collect();"#, 40_000),
    ] {
        fs::write(
            &build,
            format!(
                r#"import "anvix/core"; fn rule(i: i64) -> core::Rule {{
    let name = "r${{i}}";
    core::Rule::WriteFile {{ name:name, out:name, content:"generated" }}
}}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {{ {body} }}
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
        r#"import "anvix/core"; fn make_rule(i: i64) -> core::Rule {
    let name = "r${i}";
    core::gen_rule_with(name, "cp", name, Vec<core::Arg>(core::arg("{src:0}"), core::output_arg()),
        core::gen_options().with_inputs(core::inputs().with_sources(Vec<str>("input")))).rule
}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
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
        r#"import "anvix/core"; fn make_rule(i: i64) -> core::Rule {
    let name = "r${i}";
    core::gen_rule(name, "cp", name, [core::arg("{src:0}"), core::output_arg()],
        options: .{ inputs: .{ sources: ["input"] } }).rule
}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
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
        r#"import "anvix/core"; fn rule(i: i64) -> core::Rule {
    let name = "r${i}";
    core::Rule::WriteFile { name:name, out:name, content:"generated" }
}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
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
        r#"import "anvix/core"; import "local/rules/message" as messages;
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    Vec<core::Rule>(messages::message(ctx))
}
"#,
    )
    .unwrap();
    let rule = dir.join("rules/message/format.tyl");
    fs::write(
        &rule,
        r#"import "anvix/core"; pub fn message(ctx: core::BuildContext) -> core::Rule {
    core::Rule::WriteFile { name:"message", out:"message.txt", content:ctx.target_os }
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
        r#"import "anvix/core"; import "local/rules/message";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let x = message::broken();
    Vec<core::Rule>()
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
    fs::write(
        dir.join("WORKSPACE.tyl"),
        r#"import "anvix/core"; pub fn workspace() -> Vec<core::WorkspaceRule> { [.Project(.{ name: "demo", members: [] })] }"#,
    )
    .unwrap();
    fs::create_dir_all(dir.join("rules")).unwrap();
    fs::create_dir_all(dir.join("values")).unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; import "local/rules";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> { Vec<core::Rule>(rules::message()) }
"#,
    )
    .unwrap();
    fs::write(
        dir.join("rules/message.tyl"),
        r#"import "anvix/core"; import "local/values";
pub fn message() -> core::Rule {
    core::Rule::WriteFile { name:"message", out:"message.txt", content:values::value() }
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
    let stats = || {
        let trace: serde_json::Value =
            serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap();
        let event = trace["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "compile BUILD.tyl")
            .unwrap();
        let c = &event["args"]["tyle_compile"];
        (
            c["checked_functions"].as_u64().unwrap(),
            c["reused_functions"].as_u64().unwrap(),
            c["syntax_hits"].as_u64().unwrap(),
        )
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(build(), "one");
    let (cold, reused, hits) = stats();
    assert!(cold > 0);
    assert_eq!((reused, hits), (0, 0));
    let status = || cli(dir, &["daemon", "status"], true);
    let pid = status();
    assert!(pid.starts_with("running"));
    assert_eq!(build(), "one");
    assert!(traced("graph reuse"));
    write("two");
    assert_eq!(build(), "two");
    assert!(traced("graph analysis"));
    assert!(traced("reuse imported syntax"));
    let (checked, reused, hits) = stats();
    assert!(checked > 0 && reused > 0 && hits > 0);
    assert_eq!(checked + reused, cold);
    assert!(cli(dir, &["trace", "show"], true).contains("checked, "));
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
    fs::write(dir.join("BUILD.tyl"), r#"import "anvix/core"; import "anvix/package"; import "anvix/rust"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let env = Vec<core::EnvVar>(core::EnvVar {key:"SDK_PROBE", value:"configured"});
    let sdk = core::gen_rule_with("native", "sh", "sdk/.ready", Vec<core::Arg>(
        core::arg("-c"), core::arg("tree=$(dirname \"$1\"); mkdir -p \"$tree/include\"; printf '%s' \"$SDK_PROBE\" > \"$tree/include/demo.h\"; touch \"$1\""),
        core::arg("sdk"), core::output_arg()
    ), core::gen_options().with_inputs(core::inputs().with_env(env)).with_publish(Vec<str>("include")));
    let marker = core::write_file("manifest", "manifest.txt", "manifest");
    let configs = core::inputs().with_deps(Vec<core::Artifact>(marker.artifact, sdk.artifact)).with_env(env)
        .with_paths(Vec<core::PathEnv>(core::paths_env("SDK_HEADER", Vec<core::Artifact>(sdk.artifact), "/include/demo.h")));
    let player = rust::binary(.{ name: "player", package: "probe", bin: "probe", inputs: configs, builder: .Cargo, freshness: .Some(.DepInfo) });
    let test = rust::test("check", "probe", config: configs);
    let runtime = package::linux_app("runtime", player.artifact, "probe", options: .{ strict: false });
    let portable = package::archive_tree("archive", "probe.tar.gz", core::ArchiveFormat::TarGz,
        runtime.artifact, layout: .{ prefix: .Some("probe") });
    let meta = package::DebMetadata { package: "probe", version: "0.1.0", maintainer: "Probe",
        description: "SDK integration probe", depends: ["libc6"] };
    let installer = package::deb_tree("deb", "probe.deb", runtime.artifact, meta,
        layout: .{ tree_prefix: .Some("opt/probe") });
    let run = core::command_run_with("run-probe", "sh",
        Vec<core::Arg>(core::arg("-c"), core::arg("test \"$SDK_PROBE\" = configured && test -f \"$SDK_HEADER\"")), configs);
    Vec<core::Rule>(sdk.rule,marker.rule,player.rule,test,runtime.rule,portable.rule,installer.rule,run)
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
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext)->Vec<core::Rule> {
        Vec<core::Rule>(core::command_run("run", "cat", Vec<core::Arg>(core::input(":data"))))
    }"#,
    )
    .unwrap();
    assert!(cli(dir, &["tyle", "check", "BUILD.tyl"], false).contains("BUILD.tyl:"));
    fs::write(&file, r#"import "anvix/core"; pub fn build(ctx: core::BuildContext)->Vec<core::Rule> {
        let data = core::write_file("data", "data.txt", "sample");
        let config = core::inputs().with_paths(Vec<core::PathEnv>(core::paths_env("PATH_TO_DATA", Vec<core::Artifact>(data.artifact), "")));
        Vec<core::Rule>(data.rule, core::command_run_with("run", "cat", Vec<core::Arg>(), config))
    }"#).unwrap();
    assert!(cli(dir, &["plan", ":run"], false).contains("references undeclared artifact :data"));
}

fn assert_same_plan(dir: &std::path::Path, ts: &str, tyle: &str) {
    fs::write(dir.join("BUILD.ts"), ts).unwrap();
    fs::write(dir.join("BUILD.tyl"), tyle).unwrap();
    let plan = |lang| frontend(dir, &["plan", "//..."], true, Some(lang));
    assert_eq!(plan("ts"), plan("tyle"));
}

#[test]
fn workspace_frontends_select_and_track_local_declarations() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("settings")).unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        "import \"anvix/core\"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> { [core::write_file(\"a\",\"a\",\"a\").rule] }",
    )
    .unwrap();
    let helper = dir.join("settings/project.tyl");
    fs::write(&helper, r#"pub fn project_name() -> str { "demo" }"#).unwrap();
    let entry = dir.join("WORKSPACE.tyl");
    fs::write(&entry,r#"import "anvix/core"; import "local/settings";
pub fn workspace() -> Vec<core::WorkspaceRule> {
    [
        .Project(.{name:settings::project_name()}),
        .Toolchain {name:"bun", version:"1.4.5", provider:.Mise},
        .Rust {version:"stable",provider:.{components:["clippy"]}},
        .External(.{name:"demo", source:.Git(.{url:"https://example.org/demo.git",revision:.Branch("main")})}),
    ]
}"#).unwrap();
    cli(dir, &["tyle", "check", "WORKSPACE.tyl"], true);
    let plan = cli(dir, &["plan", "//..."], true);
    fs::write(
        dir.join("WORKSPACE.ts"),
        r#"import {workspace} from "anvix/workspace";
import {bun} from "anvix/bun";
import {rust} from "anvix/rust";
import {rustup} from "anvix/rustup";
import {git} from "anvix/git";
workspace({name:"demo"});
bun.toolchain({version:"1.4.5"});
rust.toolchain({channel:"stable",provider:rustup({components:["clippy"]})});
git.repository({name:"demo",url:"https://example.org/demo.git",branch:"main"});"#,
    )
    .unwrap();
    assert_eq!(cli(dir, &["plan", "//..."], true), plan);
    fs::write(&helper, r#"pub fn project_name() -> str { "not valid" }"#).unwrap();
    frontend(
        dir,
        &["plan", "--frontend", "ts", "//..."],
        true,
        Some("tyle"),
    );
    assert!(
        frontend(
            dir,
            &["plan", "--frontend", "tyle", "//..."],
            false,
            Some("ts")
        )
        .contains("invalid workspace name")
    );
    assert!(
        frontend(dir, &["plan", "//..."], false, Some("tyle")).contains("invalid workspace name")
    );
    cli(dir, &["plan", "//..."], true);
    fs::write(&entry, "pub fn workspace() -> bool { true }").unwrap();
    assert!(
        cli(dir, &["tyle", "check", "WORKSPACE.tyl"], false).contains("Vec<core::WorkspaceRule>")
    );
}

#[test]
fn tyle_cc_and_order_only_edges_match_ts() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(dir.join("lib.c"), "int value(void){return 42;}").unwrap();
    fs::write(
        dir.join("main.c"),
        "int value(void); int main(void){return value()!=42;}",
    )
    .unwrap();
    assert_same_plan(
        dir,
        r#"import {library,binary,test,shared} from "anvix/cc";
import {toolBuild,commandTest} from "anvix/core";
const lib=library({name:"lib",srcs:["lib.c"],flags:["-O1"]});
binary({name:"demo",srcs:["main.c"],deps:[lib],standard:"c11"});
test({name:"suite",srcs:["main.c"],deps:[lib]});
shared({name:"dyn",srcs:["lib.c"]});
const prep=toolBuild({name:"prep",tool:"echo",args:["ready"]});
commandTest({name:"check",tool:"echo",args:[],after:[prep],env:{KEY:"value"},visibility:["//visibility:private"]});"#,
        r#"import "anvix/cc"; import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let lib=cc::library("lib",["lib.c"],.{flags:["-O1"]});
        [lib.rule,
        cc::binary("demo",["main.c"],.{deps:[lib.artifact],standard:.Some("c11")}).rule,
        cc::test("suite",["main.c"],.{deps:[lib.artifact]}),
        cc::shared("dyn",["lib.c"]).rule,
        core::build_step("prep","echo",[core::arg("ready")]),
        core::command_test("check","echo",[],.{after:[":prep"],env:[.{key:"KEY",value:"value"}],visibility:.Some(["//visibility:private"])})]
    }"#,
    );
    frontend(dir, &["test", ":suite"], true, Some("tyle"));
}

#[test]
fn tyle_js_tasks_match_ts_including_script_aliases() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("app")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","workspaces":["app"]}"#,
    )
    .unwrap();
    fs::write(dir.join("app/package.json"),r#"{"name":"app","scripts":{"check":"echo check","build:web":"echo build","dev":"echo dev"}}"#).unwrap();
    assert_same_plan(
        dir,
        r#"import {jsWorkspace} from "anvix/workspace";
const js=jsWorkspace({manager:"npm"});
const check=js.task("check");
const build=js.task("build",{script:"build:web",deps:[check],outputs:["dist/**"],env:["PUBLIC"]});
js.service("dev",{deps:[build]});"#,
        r#"import "anvix/core"; import "anvix/js"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let check=js::script("check");
        let web=js::script("build",.{script:.Some("build:web"),depends_on:[check.name],outputs:["dist/**"],env:["PUBLIC"]});
        [js::workspace([check,web,js::script("dev",.{persistent:true,depends_on:[web.name]})],manager:.Some(.Npm))]
    }"#,
    );
}

#[test]
fn tyle_uv_matches_ts_offline() {
    if !Command::new("uv")
        .arg("--version")
        .output()
        .is_ok_and(|r| r.status.success())
    {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname='demo'\nversion='0.1.0'\n[build-system]\nrequires=[]\n",
    )
    .unwrap();
    assert_same_plan(
        dir,
        r#"import {sync,wheel,run,test} from "anvix/uv";
sync({name:"sync",locked:true,groups:["dev"]});
wheel({name:"wheel"});
run({name:"run",args:["python","-V"]});
test({name:"suite",args:["python","-V"]});"#,
        r#"import "anvix/core"; import "anvix/uv"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        [uv::sync("sync",.{locked:true,groups:["dev"]}),uv::wheel("wheel").rule,
         uv::run("run",["python","-V"]),uv::test("suite",["python","-V"])]
    }"#,
    );
}

#[test]
fn tyle_prebuilt_sdk_feeds_cc_and_reuses_the_cached_download() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("sdk.tar");
    let mut archive = tar::Builder::new(fs::File::create(&path).unwrap());
    let data = b"#define VALUE 42\n";
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    archive
        .append_data(&mut header, "include/value.h", &data[..])
        .unwrap();
    archive.finish().unwrap();
    drop(archive);
    let digest = blake3::hash(&fs::read(&path).unwrap()).to_hex().to_string();
    let url = reqwest::Url::from_file_path(&path).unwrap();
    fs::write(
        dir.join("main.c"),
        "#include <value.h>\nint main(void){return VALUE != 42;}",
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/cc"; import "anvix/core"; import "anvix/native"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let source=core::http_file("source","sdk.tar",.{urls:["URL"],checksum:.Blake3("DIGEST")});
        let sdk=native::sdk("sdk",.{version:"1",layers:[.{archive:source.artifact,format:.Tar}]});
        let header=native::sdk_file("header",sdk.artifact,"include/value.h");
        let suite=cc::test("suite",["main.c"],.{native:.Some(.{
            libraries:[.{sdk:sdk.artifact,linkage:.Headers,includes:["include"]}],
        })});
        [source.rule,sdk.rule,header.rule,suite]
    }"#
        .replace("URL", url.as_str())
        .replace("DIGEST", &digest),
    )
    .unwrap();
    cli(dir, &["test", ":suite"], true);
    fs::remove_file(path).unwrap();
    fs::write(
        dir.join("main.c"),
        "#include <value.h>\nint main(void){return VALUE-42;}",
    )
    .unwrap();
    cli(dir, &["test", ":suite"], true);
    cli(dir, &["build", ":header"], true);
}

#[test]
fn tyle_distribution_plans_signatures_and_reuses_one_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("BUILD.tyl"),r#"import "anvix/core"; import "anvix/package"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let exe=core::write_file("exe","demo","data");
        let app=package::mac_bundle("app",.{product:"Demo",version:"1.0.0",identifier:"org.example.demo",executable:"demo"},
            .{files:[package::archive_file("MacOS/demo",exe.artifact)]});
        let signed=package::sign_bundle("signed",app,.{identity:"-"});
        let disk=package::bundle_dmg("disk","demo.dmg",signed);
        let zip=package::archive_tree("zip","demo.zip",.Zip,signed.artifact);
        let sig=package::sign_file("sig","demo.sig",zip.artifact,.Gpg {fingerprint:"0123456789012345678901234567890123456789",armor:false});
        let win=package::desktop_package("win","demo.msi",.Msi(.{product:"Demo",version:"1.0.0",manufacturer:"Demo",upgrade_code:"01234567-89AB-CDEF-0123-456789ABCDEF"}),
            .{files:[package::archive_file("demo.exe",exe.artifact)]});
        [exe.rule,app.rule,signed.rule,disk.rule,zip.rule,sig.rule,win.rule]
    }"#).unwrap();
    let plan: serde_json::Value =
        serde_json::from_str(&cli(dir, &["plan", "//..."], true)).unwrap();
    for name in ["disk", "zip"] {
        assert_eq!(
            plan["nodes"][format!("//:{name}")]["deps"],
            serde_json::json!(["//:signed"])
        );
    }
}

#[test]
fn tyle_glob_and_target_settings_match_ts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("one.txt"), "one").unwrap();
    fs::write(dir.join("two.txt"), "two").unwrap();
    assert_same_plan(
        dir,
        r#"import {glob,fileGroup} from "anvix/core";
import {configSetting} from "anvix/config";
configSetting({name:"native",values:{cross:false,profile:"release"}});
fileGroup({name:"files",srcs:glob(["*.txt"],["two.txt"])});"#,
        r#"import "anvix/core"; import "anvix/fs"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        [core::config_setting("native",.{cross:.Some(false),profile:.Some("release")}),
         fs::glob_group("files",["*.txt"],["two.txt"]).rule]
    }"#,
    );
}

#[test]
fn tyle_tools_and_audit_match_ts_without_execution() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("lisette.toml"), "").unwrap();
    assert_same_plan(
        dir,
        r#"import {binary} from "anvix/go";
import {lisette} from "anvix/lisette";
import {unsafe} from "anvix/unsafe";
binary({name:"server",pkg:"./cmd/server",flags:["-trimpath"]});
lisette.binary({name:"app",target:"linux/amd64",goFlags:["-trimpath"]});
lisette.check({name:"check",denyWarnings:true});
unsafe(({bash})=>bash.generate({name:"report",script:"touch ran",out:"log"}));"#,
        r#"import "anvix/core"; import "anvix/tools"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        [tools::tool_binary("server",.Go("./cmd/server"),["-trimpath"]).rule,
         tools::tool_binary("app",.Lisette{target:.Some("linux/amd64")},["-trimpath"]).rule,
         tools::tool_test("check",.LisetteCheck{target:.None,deny_warnings:true}),
         core::unsafe_bash("report",.Script("touch ran"),.Generate{out:"log",package:false})]
    }"#,
    );
    let audit = frontend(dir, &["audit", "--json"], true, Some("tyle"));
    assert!(audit.contains("bash.generate") && !audit.contains("touch ran"));
    assert!(!dir.join("ran").exists());
}

#[test]
fn tyle_systemd_matches_ts_and_rejects_invalid_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let tyl = r#"import "anvix/core"; import "anvix/systemd"; import "anvix/tools"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let exe=tools::tool_binary("server",.Go("."));
        let service=systemd::deployment("demo",.{binary:exe.artifact,directory:"/opt/demo",enable:true,
            health_check:.Some(.{port:8080}),retain:.Some(3)},.{
            scope:.System{user:"demo",group:.None},description:.Some("Demo 100%"),
            environment:[.{key:"A",value:"b"}],args:[.Text("one two"),.Credential("secret")],
            credentials:[.{key:"secret",value:"/etc/secret"}],
            restart:.Some(.OnFailure),wanted_by:["multi-user.target"],private_tmp:.Some(true)
        });
        [exe.rule,service.rule,systemd::service("local","/usr/bin/demo",.{scope:.User}).rule]
    }"#;
    assert_same_plan(
        dir,
        r#"import {binary} from "anvix/go";
import {service,deployment,credential} from "anvix/systemd";
const exe=binary({name:"server"});
deployment({name:"demo",binary:exe,directory:"/opt/demo",enable:true,healthCheck:{port:8080},retain:3,
scope:"system",user:"demo",description:"Demo 100%",environment:{A:"b"},args:["one two",credential("secret")],
credentials:{secret:"/etc/secret"},restart:"on-failure",wantedBy:["multi-user.target"],privateTmp:true});
service({name:"local",executable:"/usr/bin/demo",scope:"user"});"#,
        tyl,
    );
    fs::write(
        dir.join("BUILD.tyl"),
        tyl.replace("Demo 100%", "Demo\\nUser=root"),
    )
    .unwrap();
    assert!(frontend(dir, &["plan", "//..."], false, Some("tyle")).contains("single line"));
}

#[test]
fn tyle_docker_preserves_dependency_order_without_running_docker() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    assert_same_plan(
        dir,
        r#"import {docker} from "anvix/docker";
const file=docker.file({name:"file",content:"FROM scratch"});
const image=docker.build({name:"image",tag:"demo:test",dockerfile:file,contexts:{asset:{directoryOf:file}}});
docker.save({name:"save",image,out:"demo.tar"});
docker.archive({name:"oci",tag:"demo:test",format:"oci",out:"oci.tar",platform:"linux/amd64"});"#,
        r#"import "anvix/core"; import "anvix/docker"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let file=core::write_file("file","Dockerfile","FROM scratch");
        let image=docker::build("image",.{tag:"demo:test",dockerfile:.Some(.Generated(file.artifact)),
            contexts:[.{name:"asset",source:.Generated(file.artifact)}]});
        [file.rule,image.rule,docker::save("save","demo.tar",image).rule,
         docker::archive("oci","oci.tar",.Oci,.{tag:"demo:test",platform:.Some("linux/amd64")}).rule]
    }"#,
    );
}

#[test]
fn tyle_host_tracks_package_configuration_and_bounds_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("config.toml"), "version='1.2.3'").unwrap();
    fs::write(dir.join("config.json"), r#"{"name":"test"}"#).unwrap();
    let source = r#"import "anvix/core"; import "anvix/host"; struct Config {version:str}
pub fn build(ctx:core::BuildContext) -> Vec<core::Rule> {
    let version=match json::decode(Config,host::read_toml("config.toml")) {
        .Ok(cfg) => cfg.version, .Err(_) => "bad",
    };
    [
        core::write_file("version","version",version).rule,
        core::write_file("json","config",host::read_json("config.json")).rule,
        .FileGroup {name:"files",srcs:host::glob(["*.toml"])},
        .RuleTest{name:"tests"},
    ]
}
#[test]
fn hashes() -> bool {
    host::join(["src","..","source.c"])=="source.c"
    && host::satisfies("1.2.3","^1.0")
    && host::compare("1.0.0","1.0.1")<0
    && host::sha256("abc")=="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    && host::blake3("")=="af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
}"#;
    fs::write(dir.join("BUILD.tyl"), source).unwrap();
    let plan =
        || serde_json::from_str::<serde_json::Value>(&cli(dir, &["plan", "//..."], true)).unwrap();
    assert_eq!(plan()["nodes"]["//:version"]["args"][0], "1.2.3");
    cli(dir, &["test", ":tests"], true);
    fs::write(dir.join("config.toml"), "version='1.2.4'").unwrap();
    assert_eq!(plan()["nodes"]["//:version"]["args"][0], "1.2.4");
    fs::write(
        dir.join("BUILD.tyl"),
        source.replace("config.json", "../outside.json"),
    )
    .unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    assert!(cli(dir, &["plan", "//..."], false).contains("project-relative path"));
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; import fn shell(cmd:str) -> str;
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> { [core::write_file("x","x",shell("true")).rule] }"#,
    )
    .unwrap();
    assert!(cli(dir, &["plan", "//..."], false).contains("PermissionDenied"));
}

#[cfg(target_os = "linux")]
#[test]
fn strip_preserves_the_debug_binary_and_shares_outputs_between_frontends() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("main.c"), "int main(void) { return 0; }").unwrap();
    let ts = r#"import { genRule } from "anvix/core";
import { strip } from "anvix/package";
const exe = genRule({name:"exe",tool:"cc",args:["-g","{src:0}","-o","{out}"],srcs:["main.c"],out:"demo"});
strip({name:"small",input:exe,out:"demo",provider:"gnu",mode:"debug",package:true});"#;
    let tyl = r#"import "anvix/core"; import "anvix/package"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let exe = core::gen_rule("exe", "cc", "demo", [core::arg("-g"),core::arg("{src:0}"),core::arg("-o"),core::output_arg()],
        options: .{inputs: .{sources: ["main.c"]}});
    let small = package::strip("small", exe.artifact, "demo", .{provider:.Gnu,mode:.Debug,package:true});
    [exe.rule, small.rule]
}"#;
    assert_same_plan(dir, ts, tyl);
    let build = |lang, label| {
        let output = frontend(dir, &["build", label], true, Some(lang));
        std::path::PathBuf::from(output.trim().split_once(' ').unwrap().1)
    };
    let original = build("ts", ":exe");
    let bytes = fs::read(&original).unwrap();
    let has_section =
        |data: &[u8], section: &[u8]| data.windows(section.len()).any(|w| w == section);
    assert!(has_section(&bytes, b".debug_info"));
    let debug = build("tyle", ":small");
    assert_eq!(debug, build("ts", ":small"));
    let reduced = fs::read(&debug).unwrap();
    assert!(reduced.len() < bytes.len());
    assert!(!has_section(&reduced, b".debug_info"));
    assert!(has_section(&reduced, b".symtab"));
    assert!(Command::new(&debug).status().unwrap().success());
    fs::write(dir.join("BUILD.tyl"), tyl.replace(".Debug", ".All")).unwrap();
    let all = build("tyle", ":small");
    assert_ne!(all, debug);
    assert!(!has_section(&fs::read(&all).unwrap(), b".symtab"));
    assert!(Command::new(&all).status().unwrap().success());
    assert_eq!(fs::read(&original).unwrap(), bytes);
    frontend(
        dir,
        &["package", "--out-dir", "out", ":small"],
        true,
        Some("tyle"),
    );
    assert_eq!(
        fs::read(dir.join("out/demo")).unwrap(),
        fs::read(all).unwrap()
    );
    assert!(dir.join("out/demo.sha256").is_file());

    assert_same_plan(
        dir,
        &ts.replace("\"gnu\"", "\"llvm\",tool:\"llvm-strip-19\"")
            .replace("\"debug\"", "\"unneeded\""),
        &tyl.replace(".Gnu", ".Llvm,tool:.Some(\"llvm-strip-19\")")
            .replace(".Debug", ".Unneeded"),
    );
    if Command::new("llvm-strip-19")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let llvm = build("ts", ":small");
        assert!(Command::new(llvm).status().unwrap().success());
    }
    fs::write(dir.join("BUILD.ts"), ts.replace("\"debug\"", "\"invalid\"")).unwrap();
    frontend(dir, &["check"], false, Some("ts"));
    fs::write(dir.join("BUILD.tyl"), tyl.replace(".Debug", ".Invalid")).unwrap();
    frontend(dir, &["check"], false, Some("tyle"));
}

#[test]
fn explicit_ts_selects_the_legacy_example_without_hiding_tyle_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("build.ts"),
        include_str!("../../../examples/score/build.ts"),
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        [.Fail("unsupported example platform")]
    }"#,
    )
    .unwrap();
    let ts = frontend(dir, &["plan"], true, Some("ts"));
    assert_eq!(
        frontend(dir, &["plan", "--frontend", "ts"], true, Some("tyle")),
        ts
    );
    let plan: serde_json::Value = serde_json::from_str(&ts).unwrap();
    assert_eq!(plan["bin"], "score");
    assert!(
        frontend(dir, &["check"], false, Some("tyle")).contains("unsupported example platform")
    );
}

#[test]
fn output_prefix_requires_a_declared_output_and_rejects_raw_references() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for (expr, expected) in [
        (
            r#"core::command_run("bad", "echo", [.OutputWithPrefix("-o")])"#,
            "does not declare an output",
        ),
        (
            r#"core::gen_rule("bad", "echo", "file", [.OutputWithPrefix("{dep:0}")]).rule"#,
            "use typed arguments",
        ),
    ] {
        fs::write(
            dir.join("BUILD.tyl"),
            format!("import \"anvix/core\"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {{ [{expr}] }}"),
        )
        .unwrap();
        let error = cli(dir, &["check"], false);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn embedded_formatter_checks_without_writing_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("BUILD.tyl");
    let original =
        "import \"anvix/core\"; pub fn build(ctx:core::BuildContext)->Vec<core::Rule>{[]}";
    fs::write(&file, original).unwrap();
    cli(dir.path(), &["tyle", "fmt", "--check", "BUILD.tyl"], false);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert!(cli(dir.path(), &["tyle", "fmt"], true).contains("BUILD.tyl"));
    assert_ne!(fs::read_to_string(&file).unwrap(), original);
    cli(dir.path(), &["tyle", "fmt", "--check", "."], true);
    cli(dir.path(), &["tyle", "check", "BUILD.tyl"], true);
}

#[test]
fn embedded_lsp_loads_sdk_and_tracks_sibling_entries_and_imports() {
    use serde_json::{Value, json};
    use std::{io::Write, process::Stdio};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let uri = |name: &str| {
        reqwest::Url::from_file_path(root.join(name))
            .unwrap()
            .to_string()
    };
    let build = uri("BUILD.tyl");
    let workspace = uri("WORKSPACE.tyl");
    let module = uri("rules/data.tyl");
    fs::create_dir(root.join("rules")).unwrap();
    fs::write(root.join("rules/data.tyl"), "pub fn name() -> str { 42 }").unwrap();
    let src = "import \"anvix/core\"; import \"local/rules\";\npub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {\n    [core::write_file(rules::name(), \"a\", \"b\").rule]\n}";
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(&root)
        .args(["tyle", "lsp"])
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let open = |uri: &str, text: &str| json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"version":1,"text":text}}});
    for mut message in [
        json!({"id":1,"method":"initialize","params":{}}),
        open(&build, src),
        open(&module, "pub fn name() -> str { \"data\" }"),
        json!({"id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":build},"position":{"line":2,"character":13}}}),
        json!({"id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":build},"position":{"line":2,"character":31}}}),
        open(
            &workspace,
            "import \"anvix/core\"; pub fn workspace() -> Vec<core::WorkspaceRule> { [false] }",
        ),
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":workspace,"version":2},"contentChanges":[{"text":"import \"anvix/core\"; pub fn workspace() -> Vec<core::WorkspaceRule> { [] }"}]}}),
        json!({"id":4,"method":"shutdown"}),
        json!({"method":"exit"}),
    ] {
        message["jsonrpc"] = json!("2.0");
        let body = message.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
    }
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let mut replies = vec![];
    let mut bytes = std::str::from_utf8(&result.stdout).unwrap();
    while !bytes.is_empty() {
        let (header, data) = bytes.split_once("\r\n\r\n").unwrap();
        let len = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        replies.push(serde_json::from_str::<Value>(&data[..len]).unwrap());
        bytes = &data[len..];
    }
    let response = |id: u64| &replies.iter().find(|msg| msg["id"] == id).unwrap()["result"];
    assert!(
        response(2)
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["label"] == "write_file"),
        "{replies:?}"
    );
    assert_eq!(response(3)["uri"], module);
    for file in [module, workspace] {
        let errors: Vec<_> = replies
            .iter()
            .filter(|msg| msg["params"]["uri"] == file)
            .map(|msg| !msg["params"]["diagnostics"].as_array().unwrap().is_empty())
            .collect();
        assert_eq!(errors, [true, false], "{file}: {replies:?}");
    }
}

#[test]
fn paths_env_uses_host_separator() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("BUILD.tyl"), r#"import "anvix/core"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
        let a = core::write_file("a", "a", "a");
        let b = core::write_file("b", "b", "b");
        let config = core::inputs().with_paths([core::paths_env("SEARCH", [a.artifact, b.artifact], "")]);
        [a.rule, b.rule, core::command_run_with("run", "cat", [core::input(a.artifact), core::input(b.artifact)], config)]
    }"#).unwrap();
    let plan = cli(root.path(), &["plan", ":run"], true);
    let sep = if cfg!(windows) { ";" } else { ":" };
    assert!(
        plan.contains(&format!("{{depdir:0}}{sep}{{depdir:1}}")),
        "{plan}"
    );
}

#[test]
fn windows_nsis_frontends_track_the_same_script_and_payload() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("ci.exe"), "prebuilt").unwrap();
    fs::write(dir.join("installer.nsi"), "script").unwrap();
    fs::write(dir.join("BUILD.ts"),r#"import {nsis} from "anvix/package";
nsis({name:"setup",out:"Demo Setup.exe",script:"installer.nsi",files:{"Demo App.exe":"ci.exe"},defines:{TITLE:"My App"}});"#).unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"import "anvix/core"; import "anvix/package"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let setup = package::nsis(name: "setup", out: "Demo Setup.exe", script: "installer.nsi",
        layout: .{ files:[.{path:"Demo App.exe",source:"ci.exe"}] }, defines: [.{key:"TITLE",value:"My App"}]);
    [setup.rule]
}"#,
    )
    .unwrap();
    let plan = |lang| {
        let output = frontend(
            dir,
            &["plan", "--target", "aarch64-pc-windows-msvc", ":setup"],
            true,
            Some(lang),
        );
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        value["nodes"]["//:setup"].clone()
    };
    let node = plan("tyle");
    assert_eq!(node, plan("ts"));
    assert_eq!(node["srcs"], serde_json::json!(["ci.exe", "installer.nsi"]));
    let spec: serde_json::Value = serde_json::from_str(node["args"][0].as_str().unwrap()).unwrap();
    assert_eq!(spec["arch"], "aarch64");
    assert_eq!(spec["format"], "nsis");
    assert_eq!(spec["defines"]["TITLE"], "My App");
}

#[cfg(target_os = "linux")]
#[test]
fn editing_one_package_does_not_evict_an_unrelated_daemon_graph() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for pkg in ["cold", "hot"] {
        fs::create_dir(dir.join(pkg)).unwrap();
    }
    let write = |pkg: &str, text: &str| {
        fs::write(
            dir.join(pkg).join("BUILD.tyl"),
            format!(
                r#"import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {{
    [core::write_file("data", "data.txt", "{text}").rule]
}}"#
            ),
        )
        .unwrap();
        // Keep the source ctime outside the daemon's current filesystem tick.
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    let build = |pkg: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env("ANVIX_TRACE", "1")
            .env_remove("ANVIX_CACHE_URL")
            .args(["build", "--daemon", &format!("//{pkg}:data")])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let output = String::from_utf8(result.stdout).unwrap();
        fs::read_to_string(output.trim().split_once(' ').unwrap().1).unwrap()
    };
    write("cold", "stable");
    write("hot", "a");
    assert_eq!(build("cold"), "stable");
    for value in ["a", "b", "c", "d", "e"] {
        write("hot", value);
        assert_eq!(build("hot"), value);
    }
    assert_eq!(build("cold"), "stable");
    let trace = cli(dir, &["trace", "json"], true);
    cli(dir, &["daemon", "stop"], true);
    assert!(trace.contains("graph reuse"), "{trace}");
}
