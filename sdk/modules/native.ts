import { reference, type Dependency, type Label } from "anvix/core";
import type { Exact } from "./toolchain.ts";

type Paths<T extends string> = readonly [T, ...T[]];
type Source = {
  /** The directory containing this artifact is the SDK prefix. */
  readonly sdk: Dependency;
  readonly pkgConfigDirs?: readonly string[];
};
type LibraryOptions = Source & {
  readonly includes?: readonly string[];
  readonly deps?: readonly NativeLibrary[];
  /** Extra driver arguments after the selected files, e.g. -pthread. */
  readonly linkFlags?: readonly string[];
} & (
    | { readonly linkage: "static"; readonly files: Paths<`${string}.a`> }
    | {
        readonly linkage: "shared";
        readonly files: Paths<`${string}.so` | `${string}.so.${string}` | `${string}.dylib`>;
      }
    | { readonly linkage: "headers"; readonly includes: Paths<string>; readonly files?: never }
  );

export type NativeLibrary = LibraryOptions & { readonly sdk: Label };

type SysrootOptions = Source & {
  /** Directory relative to the artifact's parent. Defaults to the parent itself. */
  readonly directory?: string;
  readonly includeDirs?: readonly string[];
  readonly libraryDirs?: readonly string[];
};
export type Sysroot = Omit<SysrootOptions, "sdk"> & {
  readonly sdk: Label;
  readonly kind: "sysroot";
};
export interface NativeInputs {
  readonly sysroot?: Sysroot;
  /** Libraries in linker order, consumers before providers. */
  readonly libraries?: readonly NativeLibrary[];
}

export function library<const T extends LibraryOptions>(
  options: Exact<LibraryOptions, T>,
): NativeLibrary {
  return { ...options, sdk: reference(options.sdk) as Label };
}

export function sysroot<const T extends SysrootOptions>(
  options: Exact<SysrootOptions, T>,
): Sysroot {
  return { ...options, kind: "sysroot", sdk: reference(options.sdk) as Label };
}

export const native = { library, sysroot };
