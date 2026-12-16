import { host, target } from "anvix/platform";
import { archive } from "anvix/package";

// Keep the existing release filenames and include the notices beside the CLI.
if (host.os === "linux") {
  const triple = target.triple;
  const binary = target.os === "windows" ? "anvix.exe" : "anvix";
  archive({
    name: "archive",
    format: "tar.gz",
    tree: "//:dist",
    files: { [binary]: "//:dist" },
    out: `anvix-${triple}.tar.gz`,
  });
}
