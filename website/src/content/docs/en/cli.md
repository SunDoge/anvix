---
title: CLI and shell completion
---

## Common commands

| Command                                    | Purpose                                                            |
| ------------------------------------------ | ------------------------------------------------------------------ |
| `anvix init`                               | Create build scripts in the current directory                      |
| `anvix tsconfig`                           | Generate TypeScript editor configuration                           |
| `anvix check`                              | Validate scripts and dependencies                                  |
| `anvix audit` | List unsafe Bash targets |
| `anvix fetch [name]`                       | Fetch [external sources](/en/external/) and apply patches          |
| `anvix update [name]`                      | Update one or all Git branch and tag pins                          |
| `anvix tyle check file.tyl` | Type-check a standalone Tyle module without executing it |
| `anvix tyle sdk [--lsp]` | Print build declarations or LSP initialization options |
| `anvix repo save [name]` | Save committed repo progress in `repo-lock/` |
| `anvix repo restore [name]` | Restore saved branches and activate overrides |
| `anvix repo edit name [--branch branch]` | Create or resume an editable Git checkout |
| `anvix repo status [name] [--fetch]` | Show local edits, pin and ahead/behind counts |
| `anvix repo pin [name] [--cargo-package package]` | Pin local commits, optionally updating a Cargo Git package |
| `anvix repo publish [--dry-run]` | Publish active repositories in dependency order, then the workspace |
| `anvix repo push name [--dry-run]` | Push the current repo branch to its configured remote |
| `anvix repo update name` | Fast-forward the declared branch and refresh its pin |
| `anvix override [name directory]`          | List or set local overrides. Remove one with `--remove name`       |
| `anvix patch name directory --output file` | Export staged changes. Use `--refresh` to replace a declared patch |
| `anvix query`                              | List targets                                                       |
| `anvix affected`                           | List targets affected by Git changes and their consumers           |
| `anvix plan :app`                          | Inspect the build graph                                            |
| `anvix build :app`                         | Build a target                                                     |
| `anvix deploy --host my-vps --dry-run :api` | [Preview Linux deployment](/en/systemd/) |
| `anvix status --host my-vps :api` | Inspect service state |
| `anvix logs -f --host my-vps :api` | Follow service logs |
| `anvix restart --host my-vps :api` | Restart a service (also `start` or `stop`) |
| `anvix history --host my-vps :api` | List releases |
| `anvix rollback --host my-vps :api` | Restore the previous release |
| `anvix package :portable` | [Export packages with SHA-256 or BLAKE3 checksums](/en/packaging/) |
| `anvix inspect :player --libs` | [Show runtime library sources and importers](/en/packaging/). Add `--json` for the manifest. |
| `anvix run :app -- --help`                 | Run a target and forward arguments                                 |
| `anvix test`                               | Run default tests                                                  |
| `anvix test :rules -t windows` | [Filter TypeScript rule tests by name](/en/typescript/#test-build-rules) |
| `anvix watch :app`                         | Rebuild when sources change                                        |
| `anvix cache stats [--json]` | [Report global cache usage](/en/cache/#global-cache-maintenance) |
| `anvix cache gc --dry-run` | Preview global cleanup across repositories |
| `anvix clean` | Clear this workspace's cached outputs and fingerprints |
| `anvix trace show`                         | Inspect the latest build timings                                   |

## Analyze Linux ELF size

```sh
anvix inspect :app --size
anvix inspect :app --size --json > /tmp/main-size.json
anvix inspect :app --size --diff main
anvix inspect :app --size --diff /tmp/main-size.json --json
anvix inspect :app --why-live usvg
```

For an app rule, inspection targets the executable before packaging. Regular builds collect no link diagnostics. Inspecting a Cargo binary relinks the final target with a temporary link map. With a supported ELF LLD map, Anvix attributes file-backed input sections to crates or static libraries and can recover functions even after stripping. Other ELF artifacts use the available symbol tables. JSON reports `attribution` as `link-map`, `symbols` or `none`. Symbol paths only approximate crate ownership. Inlining, LTO and merged constants can affect attribution.

`bytes` measures the whole file. The `sections`, `crates` and `functions` maps give overlapping views in bytes. Do not add them together. Sections without file contents such as `.bss` are excluded. The terminal shows up to 30 entries per group. JSON includes all entries. CI can read signed changes in `diff.bytes`, `diff.crates` and the other maps. Removed entries have negative deltas.

Run `--size` on a clean main checkout first. Use `--diff main` in the same workspace with the same target and configuration. A local revision index points to reports in the Anvix cache. Dirty builds leave the baseline intact. A missing baseline produces an error. Between CI jobs, pass a saved JSON report and use matching toolchains and configurations.

`--why-live` requires a Cargo binary linked with an ELF LLD that supports this option. A literal fragment may match several symbols. The terminal prints linker retention chains from root to symbol. JSON preserves object paths. These chains describe link-time reachability and may differ from runtime call stacks. Anvix keeps the configured linker.

## Audit unsafe rules

Run `anvix audit` to list Bash targets declared through [unsafe blocks](/en/typescript/) in the current configuration. By default it selects `//...`. A label selects that target and its transitive dependencies, including prerequisites in `after`. Analysis evaluates build declarations without running their Bash commands.

```sh
anvix audit
anvix audit :app
anvix audit --json //services/...
anvix audit --deny-unsafe --json > audit.json
```

Results are sorted by label. Each JSON entry has `label`, `rule` and `file` (package-relative path or `null` for inline code). The report omits script bodies, arguments and environment values. Findings are informational by default. With `--deny-unsafe`, findings cause a nonzero exit after the report is printed.

The report tracks declared targets, including those created by helpers. It does not scan inactive branches, direct calls via other command APIs, or dependency vulnerabilities.

## Find targets

```sh
anvix query --kind build           # Buildable targets
anvix query --kind run             # Runnable targets
anvix query --kind test            # Includes manual tests
anvix query --kind cargo_binary    # Filter by rule type
anvix query --json //...           # List the entire workspace as a JSON array
```

By default each line contains one label. `--json` returns `label`, rule `kind`, direct `deps` and supported `actions`. A target can support both build and run. Queries and shell completion use the same capability checks.

## Query dependencies

Try these commands from the Anvix repository root. Quote the expression so `query` receives one argument.

```sh
# List direct dependencies, excluding hello itself.
anvix query examples/graph 'deps(:hello, 1) except :hello'

# Which tests might a change to the source generator affect?
anvix query examples/graph --kind test 'rdeps(//..., //lib:source)'

# Why does hello depend on that generator?
anvix query examples/graph 'somepath(:hello, //lib:source)'
```

The last command prints the labels in path order.

```text
//:hello
//lib:greeting
//lib:source
```

Anvix implements a subset of [Bazel query](https://bazel.build/query/language) over targets. Individual files and compile actions do not appear as separate nodes.

| Expression                                 | Result                                                                        |
| ------------------------------------------ | ----------------------------------------------------------------------------- |
| `deps(x, n)`                               | Targets within n dependency edges of x, including x                           |
| `rdeps(u, x, n)`                           | Reverse dependencies up to n steps from x within u and its dependency closure |
| `somepath(x, y)`                           | A shortest path from x to y, or an empty result if unreachable                |
| `allpaths(x, y)`                           | Distinct targets on any path from x to y                                      |
| `x union y`, `x intersect y`, `x except y` | Union, intersection and difference. Short forms are `+`, `^` and `-`          |

Omit n for unlimited depth or use zero for the starting set. Surround operators with spaces. They have equal precedence and evaluate left to right unless grouped with parentheses. Inside expressions, labels match only the specified targets. Plain `query :hello` includes transitive dependencies. `--kind` filters the final result.

The default is `--output label`. `--output json` is equivalent to `--json` and preserves the original direct dependencies. `--output graph` emits Graphviz DOT with only the selected nodes and edges. Install Graphviz to render an SVG.

```sh
anvix query examples/graph --output graph 'allpaths(:all, //lib:source)' | dot -Tsvg > deps.svg
```

## Build output

`anvix build` writes artifact paths to stdout and progress and summaries to stderr. Interactive terminals show the first five cache decisions, then update every 250 decisions. Redirect stderr for a full log. The summary counts entry targets separately from cache actions, which include script compilation and artifact snapshots. Reuse includes local hits, restores and remote hits.

```sh
anvix build :app                 # Compact terminal output
anvix build -v :app              # Show every cache decision and Cargo argument
anvix build -q :app              # Hide progress and successful paths, keep diagnostics
anvix build --color never :app   # Disable color
anvix build :app 2> build.log    # Save progress and diagnostics
```

`--color` accepts `auto`, `always` and `never`. The default `auto` colors terminal stderr unless `NO_COLOR=1` or `TERM=dumb` is set. Anvix forwards explicit color options to Cargo builds. Other tools control their own colors. `RUST_LOG` controls diagnostics and `ANVIX_TRACE` controls performance reports. Progress remains visible even with both off.

## CI and AI agents

```sh
anvix build --json :app > build.ndjson
jq -r 'select(.type == "artifact") | .path' build.ndjson
anvix build -q --json :app       # Only artifact, error and summary events
```

`build --json` emits one JSON object per line and sends tool output to stderr. Dispatch on `type` and check the process exit code for success.

| Type       | Fields                                                                                                                  |
| ---------- | ----------------------------------------------------------------------------------------------------------------------- |
| `action`   | Cache action `name` and `status` such as HIT, RUN, RESTORE or REMOTE                                                    |
| `progress` | Other progress `status` and `message`                                                                                   |
| `artifact` | Target `label` and artifact `path`                                                                                      |
| `error`    | Failure `message`                                                                                                       |
| `summary`  | `success`, `duration_ms`, artifact-producing `targets`, `cache` counts and `reuse_percent` (null without cache actions) |

## Explain cache decisions

```sh
anvix explain :app
anvix explain --json //lib:core
```

Anvix finds the latest local trace for the target and compares action keys and input fingerprints with the previous build as needed. It neither rebuilds nor predicts the effect of pending edits. Cargo results and Anvix snapshots appear separately. A fingerprint combines files, tools and cache salts, so it cannot identify a specific file. Older traces without keys have limited comparisons. If tracing is disabled, run `ANVIX_TRACE=1 anvix build :app` first.

## Select targets by Git changes

```sh
anvix affected
anvix affected --since origin/main
anvix plan --affected //...
anvix build --affected //...
anvix test --since HEAD~1 //...
```

`affected` scans the entire project by default and prints only affected root labels. Other commands keep their default scope unless given `//...`. `--affected` compares HEAD with the workspace, including staged, unstaged and non-ignored untracked files. Set a base with `--since`. To compare from the branch point, use `anvix affected --since "$(git merge-base HEAD origin/main)"`.

Changes propagate through declared sources, headers, tool paths, local Cargo dependencies and JS package dependencies. Selected roots retain their unchanged prerequisites. No matching changes means no roots.

Build scripts, lockfiles or unassigned changes may select all candidates. Changes in a uv member conservatively select uv targets. Declare every input and dependency for custom commands. Anvix cannot reliably infer undeclared reads. Keep a full test run in CI.

## Shell completion

Anvix uses usage-rs to generate parsing, help and completion from one declaration. Put `anvix` on `PATH` and choose the install command for your shell. Completion calls Anvix directly and needs no separate usage installation.

```sh
anvix help build
anvix completion fish --install
anvix completion bash --install
anvix completion zsh --install
```

The installer prints the file location and activation instructions. Enable bash-completion for Bash. Omit `--install` to print the script to stdout. List supported shells with `anvix completion --help` or export KDL with `anvix __usage_spec__`.

Run `anvix check` in a new project. Successful graph analysis refreshes `.anvix/completions-v3` for loaded packages. Completion filters labels by command and suggests `:app`, `//pkg:target`, common target triples and trace IDs. Tab reads local data without running scripts. Rerun check after rule changes. Use `anvix run :app -- --help` to forward help to the program.

## Pass JSON to build scripts

Agents can stream one UTF-8 JSON object through standard input with `--input -`, pass inline JSON or use `@file`. In these equivalent examples, `input.json` contains the object from the first command.

```sh
anvix plan :version --input '{"release":{"version":"0.1.6"}}'
anvix build :version --input @input.json
anvix build :version --input - < input.json
```

### BUILD.tyl

```tyle
import "anvix/core";
import "anvix/host";

struct Release { version: str }
struct Options { release: Release }

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    match json::decode(Options, host::input_json()) {
        .Ok(cfg) => [core::write_file("version", "version.txt", cfg.release.version).rule],
        .Err(_) => [.Fail("expected release.version in --input")],
    }
}
```

### BUILD.ts

```ts
import { inputJson } from "anvix/json";

const version = inputJson((value) => {
  if (typeof value === "object" && value && "release" in value) {
    const release = value.release;
    if (typeof release === "object" && release && "version" in release &&
        typeof release.version === "string") {
      return release.version;
    }
  }
  throw new Error("expected release.version in --input");
});
```

The limit is 1 MiB. Omitting the option supplies `{}`. Files resolve relative to the caller before the CLI switches project directories. Input is read once per invocation. Restart watch to pick up file edits. The daemon distinguishes graphs by input contents. All participating build scripts can read this data. Keep secrets out of it. The project validates fields. JSON keys do not set CLI options automatically. Without a decoder, TypeScript's `inputJson()` returns `unknown`.
