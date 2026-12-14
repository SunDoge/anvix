import { distribution } from "./rules/distribution.ts";

// For Linux -> Darwin, expose just the framework imports needed by tsrs and TLS.
// Native Apple builds use the platform SDK.
const cliEnv: Record<string, string> = {};
if (__host.os === "linux" && __target?.endsWith("-apple-darwin")) {
  const triple = __target.toUpperCase().replaceAll("-", "_");
  cliEnv[`CARGO_TARGET_${triple}_RUSTFLAGS`] = "-Lframework=crates/anvix-platform/darwin";
}
const cli = cargo_binary({name: "anvix", package: "anvix", locked: true, env: cliEnv});
command_test({
  name: "tests", deps: [cli], tool: "cargo",
  args: ["test", "--workspace", "--locked", "--profile", "{profile}"],
});

command_test({
  name: "graph_example",
  tool: cli,
  args: ["test", "examples/graph", "//..."],
});

// The bundler runs on the host, even when the artifact targets another OS.
const dist = distribution({name: "dist", cli});
if (__target === undefined) {
  command_test({
    name: "dist_check",
    tool: "env",
    args: ["-i", "PATH=/missing", dist.executable, "check", "examples/graph"],
  });
}

// Run the produced executable on this workspace. Never recurse into test.
command_test({name: "selfhost", tool: cli, args: ["build", ":anvix"]});

// Optional checks have extra host dependencies. Request them by label.
command_test({name: "fmt", manual: true, tool: "cargo", args: ["fmt", "--all", "--check"]});
command_test({
  name: "lint", manual: true, tool: "cargo",
  args: ["clippy", "--workspace", "--locked", "--all-targets", "--", "-D", "warnings"],
});
for (const full of [false, true]) {
  command_test({
    name: full ? "smoke_full" : "smoke",
    manual: true,
    tool: "python3",
    srcs: ["tests/smoke.py"],
    args: ["{src:0}", "--anvix", cli, ...(full ? ["--score", "--vulkan"] : [])],
  });
}

command_test({
  name: "toolchains", manual: true, deps: [cli], tool: "cargo",
  args: ["test", "--locked", "--profile", "{profile}", "--test", "toolchains", "--", "--ignored"],
});

command_test({
  name: "cross", manual: true, deps: [cli], tool: "cargo",
  args: ["test", "--locked", "--profile", "{profile}", "--test", "graph", "cross_arm64_artifacts", "--", "--ignored"],
});

// Bun manages the site and lockfile. Keep host-only tools out of cross builds.
if (__target === undefined) {
  const docs = js_workspace({manager: "bun"});
  const inputs = ["src/**/*", "public/**/*", "astro.config.ts", "tsconfig.json"];
  const check = docs.task("check", {inputs});
  docs.task("build", {inputs, deps: [check], outputs: ["dist/**"]});
  docs.service("dev");
}
