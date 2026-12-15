import { archive } from "anvix/package";

// Keep the existing release filenames and include the notices beside the CLI.
if (__host.os === "linux") {
  const triple = __target ?? `${__host.arch}-unknown-linux-gnu`;
  const binary = triple.includes("-windows-") ? "anvix.exe" : "anvix";
  archive({
    name: "archive",
    format: "tar.gz",
    tree: "//:dist",
    files: { [binary]: "//:dist" },
    out: `anvix-${triple}.tar.gz`,
  });
}
