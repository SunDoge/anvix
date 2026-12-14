import type { Exact, Version } from "./toolchain.ts";

export type RustupRelease =
  | { channel: "nightly" | "beta"; date?: `${number}-${number}-${number}`; version?: never }
  | { channel: "stable"; date?: never; version?: never }
  | { version: Version; channel?: never; date?: never };

export type RustupComponent =
  | "rustfmt"
  | "clippy"
  | "rust-src"
  | "rust-analyzer"
  | "llvm-tools"
  | "rust-docs"
  | "rustc-dev"
  | "rust-std"
  | "rustc"
  | "cargo"
  | "rustc-codegen-cranelift";

export interface RustupOptions {
  readonly profile?: "minimal" | "default" | "complete";
  readonly components?: readonly RustupComponent[];
  readonly targets?: readonly `${string}-${string}-${string}`[];
}
export type Rustup = RustupOptions & { readonly kind: "rustup" };

export function rustup(): { readonly kind: "rustup" };
export function rustup<const T extends RustupOptions>(
  options: Exact<RustupOptions, T>,
): T & { readonly kind: "rustup" };
export function rustup(options: RustupOptions = {}): Rustup {
  return { ...options, kind: "rustup" };
}
