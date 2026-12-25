import { workspace } from "anvix/workspace";
import { git } from "anvix/git";
import { bun } from "anvix/bun";
import { rust } from "anvix/rust";
import { rustup } from "anvix/rustup";

workspace({ name: "anvix", members: ["website", "benchmarks"] });

bun.toolchain({ version: "1.4.5" });
rust.toolchain({
  channel: "nightly",
  date: "2026-10-15",
  provider: rustup({ components: ["rustfmt", "clippy"] }),
});

git.repository({
  name: "tyle",
  url: "https://github.com/SunDoge/tyle.git",
  pushUrl: "ssh://git@github.com/SunDoge/tyle.git",
  branch: "feat/explicit-sdk-modules",
});
