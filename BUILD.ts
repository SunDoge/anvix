import { distribution } from "./rules/distribution.ts";

const cli = cargo_binary({
  name: "anvix",
  locked: true,
  srcs: glob(["src/**/*.rs", "*.ts", "template.json", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]),
});

command_test({
  name: "tests",
  deps: [cli],
  srcs: glob(["tests/**/*.rs"]),
  tool: "cargo",
  args: ["test", "--profile", "{profile}", "--locked"],
});

command_test({
  name: "graph_example",
  tool: cli,
  args: ["test", "examples/graph", "//..."],
});

const dist = distribution({name: "dist", cli});
command_test({
  name: "dist_check",
  tool: "env",
  args: ["-i", "PATH=/missing", dist.executable, "check", "examples/graph"],
});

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
