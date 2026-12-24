---
title: Tyle
description: Configure a workspace and declare build targets with Tyle.
---

Anvix checks Tyle scripts before evaluation. Both frontends produce the same Rust build graph. You can migrate one package at a time.

## Choose an entry point

Anvix selects the root workspace and each package independently. If both files exist, TypeScript wins by default. Set `ANVIX_FRONTEND=tyle` to prefer Tyle. A single file is used regardless of preference. Errors in the selected file stop analysis.

```sh
anvix tyle check WORKSPACE.tyl
anvix tyle check BUILD.tyl
ANVIX_FRONTEND=tyle anvix plan //...
ANVIX_FRONTEND=ts anvix plan //...
```

## Configure a workspace

In `WORKSPACE.tyl`, return one project declaration and any providers you need. Git references use the same `anvix.lock` as TypeScript. The workspace can also declare HTTP archives, npm dependencies for TypeScript packages and a remote cache.

```text
pub fn workspace() -> Vec<WorkspaceRule> {
    [
        .Project(.{ name: "demo", members: ["website"] }),
        .Toolchain { name: "bun", version: "1.4.5", provider: .Mise },
        .Rust { version: "stable", provider: .{ components: ["clippy"] } },
    ]
}
```

In `website/BUILD.tyl`, connect scripts from the local `package.json`. Use `script` when the original name contains a colon.

```text
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let check = js_task("check");
    let web = js_task("web", .{
        script: .Some("build:web"), depends_on: [check.name], outputs: ["dist/**"],
    });
    [bun_project([check, web])]
}
```

## Compose rules

Return every rule you declare. Pass its `artifact` to consumers. For output-free steps, use `after` to require success without requesting a file.

```text
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let lib = cc_library("core", ["core.c"]);
    let app = cc_binary("demo", ["main.c"], .{ deps: [lib.artifact] });
    let verify = cc_test("suite", ["tests.c"], .{ deps: [lib.artifact] });
    [lib.rule, app.rule, verify]
}
```

The CLI prints the installed SDK with `anvix tyle sdk`. Import local modules with `import "local/rules";` and import `"anvix"` in those modules. Anvix tracks changes to imported sources and directory membership.

| Task | Tyle entry points |
| --- | --- |
| Cargo | `cargo_binary`, `cargo_library`, `cargo_suite`, `cargo_workspace` |
| C and C++ | `cc_binary`, `cc_library`, `cc_shared`, `cc_test` |
| JavaScript and Python | `bun_project`, `js_workspace`, `uv_workspace`, `uv_sync`, `uv_wheel`, `uv_test`, `uv_run` |
| Native dependencies | `http_file` → `native_sdk` → `sdk_file` or `NativeInputs` |
| Packaging | `app_tree`, `archive_tree`, `deb_tree`, `desktop_package`, `mac_bundle`, `sign_file`, `sign_bundle`, `bundle_dmg` |
| Operations | `docker_build`, `docker_save`, `docker_archive`, `systemd_service`, `systemd_deployment` |
| Commands | `build_step`, `tool_build`, `tool_binary`, `tool_test`, `gen_rule`, `command_run`, `command_test`, `unsafe_bash` |

Use `ctx.target` to select an SDK download for the target triple. List native libraries in linker order. Choose each backend explicitly. Generating a systemd deployment does not activate it. Bash commands run at execution time and appear in `anvix audit`.

## Read configuration

Use `read_json` for validated JSON text or `read_toml` for TOML converted to JSON text. Decode the result with a Tyle schema. The example expects `version = "1.2.3"` in `version.toml`. Both readers track package-local files, reject paths that escape the package and limit files to 8 MiB.

```text
import "anvix" as host;

struct Version { version: str }

pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let data = host::read_toml("version.toml");
    let info = json::decode(Version, data).unwrap_or(Version { version: "unknown" });
    [write_file("version", "version.txt", info.version).rule]
}
```

The SDK also provides `glob`, relative path operations, `compare` and `satisfies` for SemVer, and UTF-8 text digests with `sha256`, `sha512` and `blake3`. No shell command runs during analysis.

## Migration notes

Keep packages that import npm modules in TypeScript. Use the public `cargo_binary` helper in place of constructing the old `Rule::CargoBuild` variant directly.

## Bundle application scripts from BUILD.ts

The TypeScript SDK can also build Tyle source bundles for an application.
Install the Tyle CLI and fetch locked imports before building.

```ts
import { bundle } from "anvix/tyle";

bundle({
  name: "ui",
  source: "ui/main.tyl",
  srcs: ["ui/types.tyl", "tyle.toml", "tyle.lock"],
  entries: ["view", "update"],
});
```

Run `anvix build :ui` to produce `ui.tylb`. Each entry becomes a
`--entry` argument and enables tree shaking. List imported files and
lockfiles in `srcs` so that edits invalidate the action. Use `tool` to
select another Tyle CLI.

For a custom compiler, pass a host tool artifact as `compiler` and set
`out`. Anvix passes the input and output paths as the two positional
arguments. The compiler owns its output format and entry selection.

The same targets are available directly in `BUILD.tyl`:

```tyle
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let ui = tyle_bundle("ui", "ui/main.tyl",
        ["ui/types.tyl", "tyle.toml", "tyle.lock"], ["view", "update"]);
    [ui.rule]
}
```

Use `tyle_compile("ui", compiler.artifact, "ui/main.tyl", "ui.bin", sources)`
for a custom host compiler. Include its rule in the returned graph.
