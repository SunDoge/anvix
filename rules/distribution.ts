export const distribution = rule<
  {name: string; cli: Artifact},
  {executable: Artifact}
>({
  implementation(ctx, {cli}) {
    const executable = ctx.actions.run({
      tool: cli,
      srcs: ["package-lock.json"],
      args: ["bundle", "{dir}/dist"],
      out: ctx.declareFile("dist/anvix"),
    });
    return {executable};
  },
});
