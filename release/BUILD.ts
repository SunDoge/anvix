// Keep the CLI and its bundled TypeScript compiler together on extraction.
if (__target === undefined && __host.os === "linux" && __host.arch === "x86_64") {
  genrule({
    name: "archive",
    deps: ["//:dist"],
    tool: "tar",
    args: [
      "--sort=name", "--mtime=@0", "--owner=0", "--group=0", "--numeric-owner",
      "-czf", "{out}", "-C", "{depdir:0}", "anvix", "libexec",
    ],
    out: "anvix-x86_64-unknown-linux-gnu.tar.gz",
  });
}
