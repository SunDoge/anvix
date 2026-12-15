// The executable is standalone. Include Anvix and upstream license and notice files.
// GNU tar is a host tool. It never starts the target executable.
if (__host.os === "linux") {
  const triple = __target ?? `${__host.arch}-unknown-linux-gnu`;
  const binary = triple.includes("-windows-") ? "anvix.exe" : "anvix";
  genRule({
    name: "archive",
    deps: ["//:dist"],
    tool: "tar",
    args: [
      "--sort=name",
      "--mtime=@0",
      "--owner=0",
      "--group=0",
      "--numeric-owner",
      "-czf",
      "{out}",
      "-C",
      "{depdir:0}",
      binary,
      "LICENSE",
      "tsrs-LICENSE",
      "tsrs-NOTICE",
    ],
    out: `anvix-${triple}.tar.gz`,
  });
}
