import { commandRun } from "anvix/core";
import { bun } from "anvix/bun";

const benchmarks = bun.project();
benchmarks.task("check", { inputs: ["measure.ts", "tyle.ts", "graph.ts", "tsconfig.json"] });
commandRun({ name: "bench", tool: "bun", args: ["measure.ts"], deps: [":check"] });
commandRun({ name: "graph", tool: "bun", args: ["graph.ts"], deps: [":check"] });
