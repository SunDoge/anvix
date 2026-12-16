/** Normalized OS names. The original Rust triple remains available for custom targets. */
export type OS =
  | "linux"
  | "windows"
  | "macos"
  | "android"
  | "ios"
  | "wasi"
  | "emscripten"
  | "freebsd"
  | "openbsd"
  | "netbsd"
  | "none"
  | "unknown";
export type Arch =
  | "x86_64"
  | "aarch64"
  | "i686"
  | "arm"
  | "armv7"
  | "riscv64gc"
  | "wasm32"
  | "wasm64"
  | (string & {});
export type ABI = "gnu" | "musl" | "msvc" | "android" | "gnueabihf" | "unknown" | (string & {});

export interface Platform {
  readonly os: OS;
  readonly arch: Arch;
  readonly abi: ABI;
  readonly triple: string;
}
export interface Configuration {
  readonly profile: "release" | "debug";
  /** True for an explicit --target, even if it equals the host triple. */
  readonly cross: boolean;
  /** Whether --zig was passed. Individual rules can choose their own builder. */
  readonly zig: boolean;
  readonly package: string;
}

export { host, target, config } from "anvix/internal";
