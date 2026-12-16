import { ruleTest } from "anvix/test";
import { commandTest } from "anvix/core";
import { config, host, target } from "anvix/platform";
import { zigbuild } from "anvix/cargo";
import { rust } from "anvix/rust";
import { distribution } from "./rules/distribution.ts";

// For Linux -> Darwin, expose just the framework imports needed by tsrs and TLS.
// Native Apple builds use the platform SDK.
const cliEnv: Record<string, string> = {};
if (host.os === "linux" && target.os === "macos") {
  const triple = target.triple.toUpperCase().replaceAll("-", "_");
  cliEnv[`CARGO_TARGET_${triple}_RUSTFLAGS`] = "-Lframework=crates/anvix-platform/darwin";
}
const cli = rust.binary({
  name: "anvix",
  package: "anvix",
  locked: true,
  env: cliEnv,
  ...(config.cross &&
    target.os === "linux" &&
    target.abi === "gnu" && { builder: zigbuild({ glibc: "2.35" }) }),
});
commandTest({
  name: "tests",
  deps: [cli],
  tool: "cargo",
  args: ["test", "--workspace", "--locked", "--profile", "{profile}"],
});

commandTest({
  name: "graph_example",
  tool: cli,
  args: ["test", "examples/graph", "//..."],
});

// The bundler runs on the host, even when the artifact targets another OS.
const dist = distribution({ name: "dist", cli });
if (!config.cross) {
  commandTest({
    name: "dist_check",
    tool: "env",
    args: ["-i", "PATH=/missing", dist.executable, "check", "examples/graph"],
  });
}

// Run the produced executable on this workspace. Never recurse into test.
commandTest({ name: "selfhost", tool: cli, args: ["build", ":anvix"] });

// Optional checks have extra host dependencies. Request them by label.
commandTest({ name: "fmt", manual: true, tool: "cargo", args: ["fmt", "--all", "--check"] });
commandTest({
  name: "lint",
  manual: true,
  tool: "cargo",
  args: ["clippy", "--workspace", "--locked", "--all-targets", "--", "-D", "warnings"],
});
for (const full of [false, true]) {
  commandTest({
    name: full ? "smoke_full" : "smoke",
    manual: true,
    tool: "python3",
    srcs: ["tests/smoke.py"],
    args: ["{src:0}", "--anvix", cli, ...(full ? ["--score", "--vulkan"] : [])],
  });
}

commandTest({
  name: "toolchains",
  manual: true,
  deps: [cli],
  tool: "cargo",
  args: ["test", "--locked", "--profile", "{profile}", "--test", "toolchains", "--", "--ignored"],
});

commandTest({
  name: "cross",
  manual: true,
  deps: [cli],
  tool: "cargo",
  args: [
    "test",
    "--locked",
    "--profile",
    "{profile}",
    "--test",
    "graph",
    "cross_arm64_artifacts",
    "--",
    "--ignored",
  ],
});

ruleTest({ name: "rules", srcs: ["rules/distribution.test.ts"] });
