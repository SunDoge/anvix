import { rule, type Artifact } from "anvix/core";
import { config, target } from "anvix/platform";

export const distribution = rule<{ name: string; cli: Artifact }, { executable: Artifact }>({
  implementation(ctx, { cli }) {
    const windows = target.os === "windows";
    const executable = ctx.actions.run({
      tool: cli,
      args: ["bundle", "{dir}/dist", ...(config.cross ? ["--binary", cli] : [])],
      out: ctx.declareFile(windows ? "dist/anvix.exe" : "dist/anvix"),
    });
    return { executable };
  },
});
