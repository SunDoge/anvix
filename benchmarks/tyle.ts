// Linux. Compare release binaries with the same Tyle version, alternating run order.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

interface Event {
  name: string;
  pid: number;
  dur: number;
  args: {
    tyle_compile?: { checked_functions: number; reused_functions: number; syntax_hits: number };
    tyle_profile?: { vm_execution_ns: number; rule_binding_ns: number; heap_growth_bytes: number };
  };
}

function measure(binary: string, modular: boolean) {
  const cwd = mkdtempSync(join(tmpdir(), "anvix-tyle-"));
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    ANVIX_FRONTEND: "tyle",
    ANVIX_TRACE: "1",
    ANVIX_TYLE_PROFILE: "1",
  };
  delete env.ANVIX_CACHE_URL;
  const run = (...args: string[]) => {
    const r = spawnSync(binary, args, { cwd, env, encoding: "utf8" });
    if (r.status !== 0) throw r.error ?? Error(r.stderr);
    return r.stdout;
  };
  const write = (name: string, text: string) => writeFileSync(join(cwd, name), text);
  try {
    write("input", "content");
    const rule = `import "anvix/core";
fn make_rule(i: i64) -> core::Rule {
    let name = "r\${i}";
    core::gen_rule_with(name, "cp", name, Vec<core::Arg>(core::arg("{src:0}"), core::output_arg()),
        core::gen_options().with_inputs(core::inputs().with_sources(Vec<str>("input")))).rule
}`;
    if (modular) {
      mkdirSync(join(cwd, "rules"));
      write("rules/name.tyl", 'pub fn name(i: i64) -> str { "r${i}" }');
    }
    const source = modular
      ? 'import "local/rules";\n' + rule.replace('"r${i}"', "rules::name(i)")
      : rule;
    let pid = 0;
    for (let i = 0; i < 6; i++) {
      // Force analysis without changing the plan. Execute only one of the generated rules.
      write(
        "BUILD.tyl",
        `${source}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    return (0..40000).map(make_rule).collect();
}
// edit ${i}
`,
      );
      run("build", "--daemon", ":r0");
      const { traceEvents }: { traceEvents: Event[] } = JSON.parse(run("trace", "json"));
      const compile = traceEvents.find((e) => e.name === "compile BUILD.tyl");
      const graph = traceEvents.find((e) => e.name === "graph analysis");
      const profile = traceEvents.find((e) => e.args.tyle_profile)?.args.tyle_profile;
      if (!compile || !graph || !profile || (pid && pid !== compile.pid))
        throw Error("Expected reanalysis in one daemon");
      pid = compile.pid;
      const status = readFileSync(`/proc/${pid}/status`, "utf8");
      const peak = Number(/VmHWM:\s+(\d+)/.exec(status)?.[1]) / 1024;
      if (!Number.isFinite(peak)) throw Error("Missing daemon peak RSS");
      console.log(
        JSON.stringify({
          binary,
          modular,
          i,
          compile: compile.dur / 1000,
          graph: graph.dur / 1000,
          vm: profile.vm_execution_ns / 1e6,
          binding: profile.rule_binding_ns / 1e6,
          peak,
          heapGrowth: profile.heap_growth_bytes,
          ...compile.args.tyle_compile,
        }),
      );
    }
  } finally {
    try {
      run("daemon", "stop");
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  }
}
const binaries = process.argv.slice(2).map((p) => resolve(p));
if (!binaries.length) throw Error("Usage: bun benchmarks/tyle.ts BASE CANDIDATE");
for (let round = 0; round < 8; round++) {
  for (const modular of [false, true]) for (const binary of binaries) measure(binary, modular);
  binaries.reverse();
}
