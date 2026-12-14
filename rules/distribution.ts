export const distribution = rule<{ name: string; cli: Artifact }, { executable: Artifact }>({
  implementation(ctx, { cli }) {
    const windows = __target?.includes("-windows-") ?? __host.os === "windows";
    const executable = ctx.actions.run({
      tool: cli,
      args: ["bundle", "{dir}/dist", ...(__target ? ["--binary", cli] : [])],
      out: ctx.declareFile(windows ? "dist/anvix.exe" : "dist/anvix"),
    });
    return { executable };
  },
});
