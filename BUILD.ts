import { distribution } from "./rules/distribution.ts";

const cli = cargo_binary({name: "anvix", locked: true});
cargo_test({name: "tests", locked: true, deps: [cli]});

command_test({
  name: "graph_example",
  tool: cli,
  args: ["test", "examples/graph", "//..."],
});

// bundle includes the host tsrs executable. Only ship a native distribution.
if (__target === undefined) {
  const dist = distribution({name: "dist", cli});
  command_test({
    name: "dist_check",
    tool: "env",
    args: ["-i", "PATH=/missing", dist.executable, "check", "examples/graph"],
  });
}

// Run the produced executable on this workspace. Never recurse into test.
command_test({name: "selfhost", tool: cli, args: ["build", ":anvix"]});

// Optional checks have extra host dependencies. Request them by label.
command_test({name: "fmt", manual: true, tool: "cargo", args: ["fmt", "--check"]});
command_test({
  name: "lint", manual: true, tool: "cargo",
  args: ["clippy", "--locked", "--all-targets", "--", "-D", "warnings"],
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
