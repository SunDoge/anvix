import { mkdtempSync, readFileSync, rmSync, writeFileSync, appendFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

interface Trace {
  anvix: { success: boolean; daemon: boolean; duration_us: number; dropped: number };
  traceEvents: {
    pid: number;
    name: string;
    cat: string;
    dur: number;
    args: { outcome?: string };
  }[];
}

function measure(binary: string, count: number) {
  const cwd = mkdtempSync(join(tmpdir(), "anvix-bench-"));
  const env: NodeJS.ProcessEnv = { ...process.env, ANVIX_TRACE: "1" };
  delete env.ANVIX_CACHE_URL;
  delete env.RUST_LOG;
  function run(...args: string[]) {
    const result = spawnSync(binary, args, { cwd, env, encoding: "utf8", maxBuffer: 64 << 20 });
    if (result.status !== 0) throw result.error ?? Error(result.stderr.slice(-2000));
    return result.stdout;
  }
  const write = (name: string, data: string) => writeFileSync(join(cwd, name), data);
  function sample(scenario: string, expectedRuns: number, restores = 0) {
    const start = performance.now();
    const outputs = run("build");
    const wall = performance.now() - start;
    const { anvix, traceEvents }: Trace = JSON.parse(run("trace", "json"));
    const events = traceEvents.filter((e) => e.cat === "cache" && e.name.startsWith("//:"));
    const actions = (kind: string) => events.filter((e) => e.args.outcome === kind).length;
    if (
      !anvix.success ||
      !anvix.daemon ||
      anvix.dropped ||
      events.length !== count ||
      actions("run") !== expectedRuns ||
      actions("restore") !== restores ||
      actions("hit") !== count - expectedRuns - restores
    ) {
      throw Error(
        `${scenario}: ${events.length} actions, ${actions("run")} runs, ${actions("restore")} restores, ${anvix.dropped} dropped`,
      );
    }
    const first = traceEvents[0];
    if (!first) throw Error("Empty build trace");
    const status = readFileSync(`/proc/${first.pid}/status`, "utf8");
    const peak = Number(/VmHWM:\s+(\d+)/.exec(status)?.[1]) / 1024;
    if (!Number.isFinite(peak)) throw Error("Missing daemon peak memory");
    const queue = traceEvents
      .filter((e) => e.cat === "scheduler")
      .reduce((sum, e) => sum + e.dur, 0);
    const output = (index: number) => {
      const label = `//:copy${index} `;
      const file = outputs
        .split("\n")
        .find((line) => line.startsWith(label))
        ?.slice(label.length);
      if (!file || !resolve(file).startsWith(join(cwd, ".anvix", "cache") + "/")) {
        throw Error(`Unexpected artifact path for ${label}`);
      }
      return file;
    };
    const leaf = output(1);
    if (
      readFileSync(leaf, "utf8") !== readFileSync(join(cwd, "private"), "utf8") ||
      readFileSync(output(2), "utf8") !== readFileSync(join(cwd, "shared"), "utf8")
    ) {
      throw Error(`Stale output in ${scenario}`);
    }
    if (scenario === "leaf") rmSync(leaf);
    return {
      scenario,
      wall,
      engine: anvix.duration_us / 1000,
      peak,
      queue: queue / 1000,
      runs: expectedRuns,
      restores,
    };
  }
  try {
    write("shared", "a");
    write("private", "x");
    write(
      "BUILD.ts",
      `
      import { genRule } from "anvix/core";
      const shared = genRule({name:"shared", srcs:["shared"], tool:"cp", args:["{src:0}", "{out}"], out:"data"});
      for (let i = 1; i < ${count}; i++) {
        genRule({name:"copy" + i, srcs:i === 1 ? ["private"] : [], deps:[shared],
          tool:"cp", args:[i === 1 ? "{src:0}" : "{dep:0}", "{out}"], out:"data"});
      }`,
    );
    const cold = sample("cold", count);
    const warm = sample("warm", 0);
    const noop = Array.from({ length: 5 }, () => sample("no-op", 0)).sort(
      (a, b) => a.wall - b.wall,
    )[2];
    if (!noop) throw Error("Missing median");
    write("private", "xx");
    const leaf = sample("leaf", 1);
    const restore = sample("restore", 0, 1);
    write("shared", "aa");
    return [cold, warm, noop, leaf, restore, sample("fan-out", count)];
  } finally {
    try {
      run("daemon", "stop");
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  }
}

const [candidate, baseline] = process.argv.slice(2).map((p) => resolve(p));
if (!candidate) throw Error("Usage: anvix run //benchmarks:bench -- CANDIDATE [BASE]");
const rows = [
  "| Targets | Scenario | Base ms | Wall ms | Change | Engine ms | Base peak MiB | Peak MiB | Queue ms (sum) | Runs | Restores |",
  "|---:|:---|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
];
for (const n of [100, 1000, 10000]) {
  const base = baseline ? measure(baseline, n) : undefined;
  for (const [i, m] of measure(candidate, n).entries()) {
    const before = base?.[i]?.wall;
    const delta = before ? ((m.wall / before - 1) * 100).toFixed(1) + "%" : "-";
    rows.push(
      `| ${n} | ${m.scenario} | ${before?.toFixed(2) ?? "-"} | ${m.wall.toFixed(2)} | ${delta} | ${m.engine.toFixed(2)} | ${base?.[i]?.peak.toFixed(1) ?? "-"} | ${m.peak.toFixed(1)} | ${m.queue.toFixed(2)} | ${m.runs} | ${m.restores} |`,
    );
  }
}
const report = rows.join("\n") + "\n";
console.log(report);
if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, report);
