import { bun } from "anvix/bun";

const docs = bun.project();
const inputs = ["src/**/*", "public/**/*", "astro.config.ts", "tsconfig.json"];
const check = docs.task("check", { inputs });
const build = docs.task("build", { inputs, deps: [check], outputs: ["dist/**"] });
docs.service("dev");
docs.service("preview", { deps: [build] });
