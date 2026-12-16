import { workspace } from "anvix/cargo";
import { native } from "anvix/native";
import { app, archive } from "anvix/package";
import { host, target } from "anvix/platform";
import { windowsRuntime, macRuntime } from "./rules/runtimes.ts";

if (target.os === "windows") windowsRuntime();
else if (target.os === "macos") macRuntime();
else {
  // This relocation tool runs on the build host.
  if (host.triple !== "x86_64-unknown-linux-gnu")
    throw Error("the Debian demo requires an x86_64 GNU/Linux host");
  const tools = native.prebuilt({
    name: "elf-tools",
    version: "0.18.0-1.4",
    sources: {
      "x86_64-unknown-linux-gnu": {
        format: "deb",
        urls: ["https://deb.debian.org/debian/pool/main/p/patchelf/patchelf_0.18.0-1.4_amd64.deb"],
        sha256: "1d39a7973504a4a5eb4101293cca142b83055a5a0f94e1d4286ded2563289b92",
      },
    },
  });
  const patchelf = tools.file({ name: "patch", path: "usr/bin/patchelf" });
  const version = "1.26.2-2";
  const pool = "https://deb.debian.org/debian/pool/main/g/gstreamer1.0";
  const lib = "lib/x86_64-linux-gnu";
  const gst = native.prebuilt({
    name: "gst",
    version,
    sources: {
      "x86_64-unknown-linux-gnu": [
        {
          urls: [`${pool}/libgstreamer1.0-0_${version}_amd64.deb`],
          sha256: "08b463307fbde5496a346b1bb300b465cd22bd326f6f4634f482bf441af28a9b",
          format: "deb",
        },
        {
          urls: [`${pool}/libgstreamer1.0-dev_${version}_amd64.deb`],
          sha256: "40fbcf46c24fa453c96134bb868b1ad664c7815c0cb512cc0ba3c949371f1296",
          format: "deb",
        },
      ],
    },
    stripPrefix: "usr",
    relocatePrefix: "/usr",
    includes: ["include/gstreamer-1.0"],
    libraryDirs: [lib],
    pkgConfigDirs: [`${lib}/pkgconfig`],
    files: [`${lib}/libgstreamer-1.0.so`],
    runtime: {
      directory: lib,
      libraries: ["libgst*.so.*"],
      plugins: { [`${lib}/gstreamer-1.0`]: ["libgstcoreelements.so"] },
      licenses: ["share/doc/libgstreamer1.0-0/copyright"],
    },
  });

  workspace({ locked: true, native: { libraries: [gst.library] } });
  const tree = app({
    name: "staged",
    binary: ":media",
    executable: "media",
    runtimeDeps: [gst],
    linux: {
      patchelf,
      libraries: {
        system: [
          "libgcc_s.so.*",
          "libc.so.*",
          "ld-linux*",
          "libgobject-*",
          "libglib-*",
          "libgmodule-*",
          "libm.so.*",
        ],
      },
    },
  });
  archive({ name: "portable", tree, format: "tar.gz" });
}
