import { zigBinary, zigTest } from "anvix/tools";
import { genRule, type Artifact, type Target } from "anvix/core";
import type { Exact } from "./toolchain.ts";

const architectures = {
  x86_64: "x86_64",
  aarch64: "aarch64",
  i686: "x86",
  riscv64gc: "riscv64",
} as const;
type Arch = keyof typeof architectures;
export type GlibcVersion = `2.${bigint}`;
export interface ZigOptions {
  readonly target: `${Arch}-unknown-linux-gnu`;
  readonly glibc: GlibcVersion;
}
type ConfigFile = Pick<Target, "name" | "visibility">;
export interface ZigToolchain extends ZigOptions {
  readonly kind: "zig";
  readonly autotools: Readonly<Record<"CC" | "CXX" | "AR" | "RANLIB", string>>;
  cmake(options: ConfigFile): Artifact;
  meson(options: ConfigFile): Artifact;
}

/** Select Zig CC/C++ and cargo-zigbuild with a shared Linux GNU baseline. */
export function toolchain<const T extends ZigOptions>(
  options: Exact<ZigOptions, T>,
): ZigToolchain & T {
  const { target, glibc } = options;
  const arch = target.split("-")[0] as Arch;
  if (!Object.hasOwn(architectures, arch) || target !== arch + "-unknown-linux-gnu")
    throw Error("unsupported Zig Linux target " + target);
  if (!/^2\.(0|[1-9][0-9]*)$/.test(glibc) || Number(glibc.slice(2)) > 65535)
    throw Error("invalid glibc version " + glibc);
  const cpu = architectures[arch];
  const triple = cpu + "-linux-gnu." + glibc;
  const file = (options: ConfigFile, out: string, body: string) =>
    genRule({ ...options, tool: "anvix:write-file", out, args: [body] });
  return {
    ...options,
    kind: "zig",
    autotools: {
      CC: "zig cc -target " + triple,
      CXX: "zig c++ -target " + triple,
      AR: "zig ar",
      RANLIB: "zig ranlib",
    },
    cmake(options: ConfigFile) {
      return file(
        options,
        "zig.cmake",
        `set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR ${cpu})
set(CMAKE_C_COMPILER zig cc -target ${triple})
set(CMAKE_CXX_COMPILER zig c++ -target ${triple})
`,
      );
    },
    meson(options: ConfigFile) {
      return file(
        options,
        "zig.ini",
        `[binaries]
c = ['zig', 'cc', '-target', '${triple}']
cpp = ['zig', 'c++', '-target', '${triple}']
ar = ['zig', 'ar']
[host_machine]
system = 'linux'
cpu_family = '${cpu}'
cpu = '${cpu}'
endian = 'little'
`,
      );
    },
  };
}
export const binary = zigBinary;
export const test = zigTest;
export const zig = { toolchain, binary, test };
