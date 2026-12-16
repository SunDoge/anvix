import { workspace } from "anvix/workspace";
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
