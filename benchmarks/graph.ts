// Compare release binaries with identical Tyle support on Linux with GNU time.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const binaries = process.argv.slice(2).map((path) => resolve(path));
if (!binaries.length) throw Error("Usage: bun benchmarks/graph.ts BASE [CANDIDATE]");
const targets = 40_000;

function median(samples: number[]) {
  samples.sort((a, b) => a - b);
  const left = samples[Math.floor((samples.length - 1) / 2)];
  const right = samples[Math.floor(samples.length / 2)];
  if (left === undefined || right === undefined) throw Error("Missing sample");
  return (left + right) / 2;
}

for (const packages of [1, 250]) {
  const cwd = mkdtempSync(join(tmpdir(), "anvix-plan-"));
  try {
    for (let i = 0; i < packages; i++) {
      const dir = join(cwd, "pkg" + i);
      mkdirSync(dir);
      writeFileSync(
        join(dir, "BUILD.tyl"),
        `import "anvix/core";
fn make_rule(i: i64) -> core::Rule {
    let name = "r\${i}";
    core::write_file(name, name, "ok").rule
}
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    (0..${targets / packages}).map(make_rule).collect()
}
`,
      );
    }
    const runs = binaries.map((binary) => ({ binary, wall: [] as number[], rss: [] as number[] }));
    let expected: Buffer | undefined;
    // Warm the filesystem and completion index, then alternate execution order.
    for (let round = 0; round <= 6; round++) {
      for (const run of runs) {
        const start = performance.now();
        // Collect the child peak independently of Bun's own buffers and prior children.
        const result = Bun.spawnSync(
          ["/usr/bin/time", "-o", "peak", "-f", "%M", run.binary, "plan", "//..."],
          {
            cwd,
            env: { ...process.env, ANVIX_FRONTEND: "tyle", ANVIX_TRACE: "0" },
            stdout: "pipe",
            stderr: "pipe",
          },
        );
        const elapsed = performance.now() - start;
        if (!result.success) throw Error(result.stderr.toString());
        if (!expected) {
          expected = result.stdout;
          const plan = JSON.parse(expected.toString()) as {
            nodes: Record<string, unknown>;
            roots: string[];
          };
          if (Object.keys(plan.nodes).length !== targets || plan.roots.length !== targets)
            throw Error("Incomplete graph");
        } else if (!expected.equals(result.stdout)) {
          throw Error(`Plan changed for ${run.binary}, ${packages} packages, round ${round}`);
        }
        if (round) {
          run.wall.push(elapsed);
          const peak = Number(readFileSync(join(cwd, "peak"), "utf8")) / 1024;
          if (!Number.isFinite(peak) || peak <= 0) throw Error("Missing process peak RSS");
          run.rss.push(peak);
        }
      }
      runs.reverse();
    }
    for (const { binary, wall, rss } of runs.reverse()) {
      console.log(
        JSON.stringify({ binary, packages, targets, medianMs: median(wall), peakMiB: median(rss) }),
      );
    }
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}
