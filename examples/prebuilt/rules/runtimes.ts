// Package the vendor's gst-inspect binary to test the target runtime independently of Rust.
import { native } from "anvix/native";
import { app, archive } from "anvix/package";

export function windowsRuntime() {
  const sdk = native.prebuilt({
    name: "gst",
    version: "1.26.11",
    sources: {
      "x86_64-pc-windows-msvc": {
        format: "msi",
        urls: [
          "https://gstreamer.freedesktop.org/data/pkg/windows/1.26.11/msvc/gstreamer-1.0-msvc-x86_64-1.26.11.msi",
        ],
        sha256: "31cbc21fa0950b5c1e79c80959b2799805cb05a7a35953a13a9f790776137605",
        extract: { tool: "msiextract", args: ["-C", "{dir}", "{archive}"] },
      },
    },
    stripPrefix: "PFiles64/gstreamer/1.0/msvc_x86_64",
    runtime: {
      libraries: [
        "gst*.dll",
        "glib-*.dll",
        "gobject-*.dll",
        "gmodule-*.dll",
        "intl-*.dll",
        "ffi-*.dll",
        "pcre2-*.dll",
      ],
      plugins: { "lib/gstreamer-1.0": ["gstcoreelements.dll"] },
    },
  });
  const bin = sdk.file({ name: "inspect", path: "bin/gst-inspect-1.0.exe" });
  const tree = app({
    name: "app",
    binary: bin,
    executable: "gst-inspect",
    runtimeDeps: [sdk],
    windows: {
      libraries: {
        system: [
          "advapi32.dll",
          "api-ms-win-*.dll",
          "kernel32.dll",
          "ole32.dll",
          "shell32.dll",
          "user32.dll",
          "vcruntime140.dll",
          "ws2_32.dll",
        ],
      },
    },
  });
  archive({ name: "portable", tree });
}

export function macRuntime() {
  const universal = {
    format: "pkg",
    urls: [
      "https://gstreamer.freedesktop.org/data/pkg/osx/1.28.9/gstreamer-1.0-1.28.9-universal.pkg",
    ],
    sha256: "05d27c8e9b4374bbcf1788cf1604bb4b1a4bdcbdc13bc37b67d3a225c8aa86a6",
    extract: {
      tool: "pkgutil",
      args: ["--expand-full", "{archive}", "{dir}"],
      roots: [
        "base-system-1.0-1.28.9-universal.pkg/Payload",
        "gstreamer-1.0-core-1.28.9-universal.pkg/Payload",
      ],
    },
  } as const;
  const sdk = native.prebuilt({
    name: "gst",
    version: "1.28.9",
    sources: { "aarch64-apple-darwin": universal, "x86_64-apple-darwin": universal },
    runtime: {
      libraries: [
        "libgst*.dylib",
        "libglib*.dylib",
        "libgio*.dylib",
        "libgobject*.dylib",
        "libgmodule*.dylib",
        "libintl*.dylib",
        "libpcre*.dylib",
        "libffi*.dylib",
      ],
      plugins: { "lib/gstreamer-1.0": ["libgstcoreelements.dylib"] },
    },
  });
  const bin = sdk.file({ name: "inspect", path: "bin/gst-inspect-1.0" });
  const tree = app({
    name: "app",
    binary: bin,
    executable: "gst-inspect",
    runtimeDeps: [sdk],
    macos: {
      libraries: {
        system: [
          "AppKit",
          "Foundation",
          "libSystem.B.dylib",
          "libobjc.A.dylib",
          "CoreFoundation",
          "libiconv.2.dylib",
          "CoreServices",
          "Carbon",
          "libresolv.9.dylib",
          "libc++.1.dylib",
          "Security",
          "libz.1.dylib",
        ],
      },
    },
  });
  archive({ name: "portable", tree, format: "zip" });
}
