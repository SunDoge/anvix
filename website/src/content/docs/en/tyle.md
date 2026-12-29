---
title: Tyle
description: Configure a workspace and declare build targets with Tyle.
---

Anvix checks Tyle scripts before evaluation. Both frontends produce the same Rust build graph. You can migrate one package at a time.

## Import SDK modules

Each file imports its own modules. The SDK adds no global names. `name` is the Anvix target name. Cargo's `package` and `bin` each default to `name`. Set them independently when they differ.

```text
import "anvix/core";
import "anvix/rust";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let app = rust::binary(.{ name: "app", locked: true });
    let cli = rust::binary(.{
        name: "admin", package: "admin-tools", bin: "admin-cli", locked: true,
    });
    [app.rule, cli.rule]
}
```

## Choose an entry point

Anvix selects the root workspace and each package independently. When both scripts exist, `--frontend ts` or `--frontend tyle` takes precedence over `ANVIX_FRONTEND`. With neither set, the installed CLI prefers TypeScript and this repository's `./anvix` launcher prefers Tyle. A single script is used regardless of preference. Errors in the selected script stop analysis.

Use `--fe` as a shorthand for `--frontend`. Specify it once, before or after the subcommand.

```sh
anvix tyle check WORKSPACE.tyl
anvix tyle check BUILD.tyl
anvix plan --fe tyle //...
anvix plan --fe ts //...
```

## Configure a workspace

In `WORKSPACE.tyl`, return one project declaration and any providers you need. Git references use the same `anvix.lock` as TypeScript. The workspace can also declare HTTP archives, npm dependencies for TypeScript packages and a remote cache.

```text
import "anvix/core";
pub fn workspace() -> Vec<core::WorkspaceRule> {
    [
        .Project(.{ name: "demo", members: ["website"] }),
        .Toolchain { name: "bun", version: "1.4.5", provider: .Mise },
        .Rust { version: "stable", provider: .{ components: ["clippy"] } },
    ]
}
```

In `website/BUILD.tyl`, connect scripts from the local `package.json`. Use `script` when the original name contains a colon.

```text
import "anvix/core";
import "anvix/js";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let check = js::script(name: "check");
    let web = js::script(name: "web", options: .{
        script: .Some("build:web"), depends_on: [check.name], outputs: ["dist/**"],
    });
    [js::bun_project([check, web])]
}
```

## Compose rules

Return every rule you declare. Pass its `artifact` to consumers. For output-free steps, use `after` to require success without requesting a file.

```text
import "anvix/cc";
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let lib = cc::library(name: "core", sources: ["core.c"]);
    let app = cc::binary(name: "demo", sources: ["main.c"], options: .{ deps: [lib.artifact] });
    let verify = cc::test(name: "suite", sources: ["tests.c"], options: .{ deps: [lib.artifact] });
    [lib.rule, app.rule, verify]
}
```

The CLI prints the installed SDK with `anvix tyle sdk`. Import local modules with `import "local/rules";` and import `"anvix/core"` in those modules. Anvix tracks changes to imported sources and directory membership.

| Task | Tyle entry points |
| --- | --- |
| Cargo | `rust::binary`, `rust::library`, `rust::suite`, `rust::workspace` |
| C and C++ | `cc::binary`, `cc::library`, `cc::shared`, `cc::test` |
| JavaScript and Python | `js::bun_project`, `js::workspace`, `uv::workspace`, `uv::sync`, `uv::wheel`, `uv::test`, `uv::run` |
| Native dependencies | `core::http_file` → `native::sdk` → `native::sdk_file` or `NativeInputs` |
| Packaging | `package::app_tree`, `package::archive_tree`, `package::deb_tree`, `package::desktop_package`, `package::mac_bundle`, `package::sign_file`, `package::sign_bundle`, `package::bundle_dmg` |
| Operations | `docker::build`, `docker::save`, `docker::archive`, `systemd::service`, `systemd::deployment` |
| Commands | `core::build_step`, `tools::tool_build`, `tools::tool_binary`, `tools::tool_test`, `core::gen_rule`, `core::command_run`, `core::command_test`, `core::unsafe_bash` |

Use `ctx.target` to select an SDK download for the target triple. List native libraries in linker order. Choose each backend explicitly. Generating a systemd deployment does not activate it. Bash commands run at execution time and appear in `anvix audit`.

## Read configuration

Use `host::read_json` for validated JSON text or `host::read_toml` for TOML converted to JSON text. Decode the result with a Tyle schema. The example expects `version = "1.2.3"` in `version.toml`. Both readers track package-local files, reject paths that escape the package and limit files to 8 MiB.

```text
import "anvix/core";
import "anvix/host";
struct Version { version: str }

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let data = host::read_toml("version.toml");
    let info = json::decode(Version, data).unwrap_or(Version { version: "unknown" });
    [core::write_file(name: "version", out: "version.txt", content: info.version).rule]
}
```

The SDK also provides `host::glob`, relative path operations, `host::compare` and `host::satisfies` for SemVer, and UTF-8 text digests with `host::sha256`, `host::sha512` and `host::blake3`. No shell command runs during analysis.

## Migration notes

Keep packages that import npm modules in TypeScript. Use the public `rust::binary` helper in place of constructing the old `Rule::CargoBuild` variant directly.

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
import "anvix/core";
import "anvix/tyle";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let ui = tyle::bundle(name: "ui", source: "ui/main.tyl",
        sources: ["ui/types.tyl", "tyle.toml", "tyle.lock"], entries: ["view", "update"]);
    [ui.rule]
}
```

Use `tyle::compile(name: "ui", compiler: compiler.artifact, source: "ui/main.tyl", out: "ui.bin", sources: sources)`
for a custom host compiler. Include its rule in the returned graph.
