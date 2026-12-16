use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str], ok: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(root)
        .args(args)
        .env("ANVIX_CACHE_DIR", "off")
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), ok, "{args:?}: {message}");
    message
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("rules")).unwrap();
    fs::write(
        dir.path().join("BUILD.ts"),
        r#"
        import { ruleTest } from "anvix/test";
        import { glob, alias } from "anvix/core";
        const suite=ruleTest({name:"suite",srcs:glob(["rules/**/*.test.ts"])});
        alias({name:"unit",actual:suite});
        ruleTest({name:"extra",srcs:["rules/manual.ts"],manual:true});
    "#,
    )
    .unwrap();
    fs::write(
        dir.path().join("rules/manual.ts"),
        r#"import {test} from "anvix/test";test("manual",()=>{throw Error("manual only")});"#,
    )
    .unwrap();
    dir
}

#[test]
fn isolated_test_files_hooks_filters_and_failures() {
    let dir = project();
    let root = dir.path();
    fs::write(root.join("rules/one.test.ts"),r#"
        import {test, it, expect, describe, beforeEach, afterEach, beforeAll, afterAll} from "anvix/test";
        const log:string[]=[];
        beforeAll(()=>log.push("start"));
        beforeEach(()=>log.push("before"));
        afterEach(()=>log.push("after"));
        describe("math",()=>{
            beforeEach(()=>log.push("inner"));
            test.each([[1,2],[2,3]])("inc %d",async (a,b)=>{
                await Promise.resolve();
                expect(a+1).toBe(b);
                expect(log.slice(-2)).toEqual(["before","inner"]);
            });
            test.skip("skip",()=>{throw Error("skip")});
            test.todo("pending");
        });
        afterAll(()=>expect(log).toEqual(["start","before","inner","after","before","inner","after"]));
        Object.assign(globalThis,{leak:true});
    "#).unwrap();
    fs::write(
        root.join("rules/two.test.ts"),
        r#"
        import {it, expect, describe} from "anvix/test";
        describe.each(["a","b"])("file %s",letter=>{
            it("isolated",()=>{
                expect("leak" in globalThis).toBe(false);
                expect([letter]).toContain(letter);
                expect([1]).not.toHaveLength(0);
                expect(()=>{throw Error("hello")}).toThrow(/hello/);
                expect(new Set([1,2])).toEqual(new Set([2,1]));
            });
        });
    "#,
    )
    .unwrap();
    let msg = run(root, &["test", "-j", "2"], true);
    assert!(
        msg.contains("4 passed, 0 failed, 1 skipped, 1 todo"),
        "{msg}"
    );
    assert!(!msg.contains("manual only"));
    let msg = run(root, &["test", ":unit", "-t", "^file a"], true);
    assert!(
        msg.contains("1 passed") && !msg.contains("PASS math"),
        "{msg}"
    );
    assert!(run(root, &["test", "-t", "nothing"], false).contains("no matching"));
    assert!(run(root, &["test", ":extra"], false).contains("manual only"));
    assert!(run(root, &["build", ":suite"], false).contains("use test"));
    fs::write(
        root.join("rules/one.test.ts"),
        r#"
        import {test,expect} from "anvix/test";
        test("bad assertion",()=>expect("actual").toBe("wanted"));
        test("rejected",async()=>{throw Error("rejection")});
        test("continued",()=>{});
    "#,
    )
    .unwrap();
    let msg = run(root, &["test", "//..."], false);
    for needle in [
        "bad assertion",
        "wanted",
        "rejection",
        "PASS continued",
        "2 failed",
    ] {
        assert!(msg.contains(needle), "{msg}");
    }
    fs::write(root.join("rules/two.test.ts"), "const x: number='bad';").unwrap();
    assert!(run(root, &["test"], false).contains("TS2322"));
}

#[test]
fn simulated_platform_and_declarations_are_scoped() {
    let dir = project();
    let root = dir.path();
    fs::write(root.join("rules/platform.test.ts"),r#"
        import {test, expect} from "anvix/test";
        import {analyze} from "anvix/testing";
        import {target,config} from "anvix/platform";
        import {configSetting,select} from "anvix/config";
        import {archive} from "anvix/package";
        import {packageDefaults} from "anvix/core";
        test("repeated",()=>{
          const original=target;
          const build=()=>{
            packageDefaults({visibility:["//visibility:public"]});
            const win=configSetting({name:"windows",values:{os:"windows"}});
            archive({name:select({[win]:"win","//conditions:default":"unix"}),files:{"a":"a"}});
          };
          const win=analyze({target:"x86_64-pc-windows-msvc",build});
          expect(win.targets).toHaveLength(2);
          expect(win.targets[1]?.name).toBe("win");
          expect(win.outputs).toContain("win-x86_64-pc-windows-msvc.zip");
          expect(analyze({target:"aarch64-apple-darwin",build}).targets[1]?.name).toBe("unix");
          expect(()=>analyze({target:"aarch64-apple-darwin",build:()=>{throw Error("oops")}})).toThrow("oops");
          expect(target).toBe(original);
          expect(config.cross).toBe(false);
          expect(analyze(()=>{}).targets).toEqual([]);
        });
    "#).unwrap();
    run(root, &["test", ":suite"], true);
}

#[test]
fn coverage_snapshots_and_spies() {
    let dir = project();
    let root = dir.path();
    fs::write(
        root.join("rules/helper.ts"),
        r#"
        export const label = "标签";
        export const add = (n: number) => n + 1;
        export function unused(){return 0;}
        export const counter = {value: 2, read(){return this.value;}};
    "#,
    )
    .unwrap();
    let path = root.join("rules/math.test.ts");
    let test = r#"
        import {test,expect,spyOn,mock} from "anvix/test";
        import {add,label,counter} from "./helper.ts";
        test("snapshot",()=>{
            const m=mock(add);
            expect(m(1)).toBe(2);
            expect(m).toHaveBeenCalledWith(1);
            m.mockClear();
            expect(m).not.toHaveBeenCalled();
            const spy=spyOn(counter,"read");
            expect(counter.read()).toBe(2);
            spy.mockReturnValue(10);
            expect(counter.read()).toBe(10);
            expect(spy).toHaveBeenCalledTimes(2);
            spy.mockRestore();
            expect(counter.read()).toBe(2);
            expect({key:label,value:add(123)}).toMatchSnapshot();
        });
    "#;
    fs::write(&path, test).unwrap();
    assert!(run(root, &["test"], false).contains("Snapshot mismatch"));
    let msg = run(root, &["test", "-u", "--coverage"], true);
    assert!(msg.contains("helper.ts: 2/3"), "{msg}");
    run(root, &["test", "--coverage"], true);
    fs::write(&path, test.replace("add(123)", "add(124)")).unwrap();
    assert!(run(root, &["test"], false).contains("Snapshot mismatch"));
    run(root, &["test", "--update-snapshots"], true);
    run(root, &["test"], true);
}
