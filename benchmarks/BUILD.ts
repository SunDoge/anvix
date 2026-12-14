import { bun } from "anvix/bun";

const benchmarks = bun.project();
benchmarks.task("check", { inputs: ["measure.ts", "tsconfig.json"] });
command_run({ name: "bench", tool: "bun", args: ["measure.ts"], deps: [":check"] });
