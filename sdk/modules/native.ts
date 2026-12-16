import {
  genRule,
  reference,
  type Artifact,
  type Dependency,
  type Label,
  type Visibility,
} from "anvix/core";
import type { Exact } from "./toolchain.ts";

import { http } from "./http.ts";
import { target } from "anvix/platform";
import type { Checksum, ArchiveUrl } from "./providers/archive.ts";

type NonEmpty<T> = readonly [T, ...T[]];
type Source = {
  /** The directory containing this artifact is the SDK prefix. */
  readonly sdk: Dependency;
  readonly pkgConfigDirs?: readonly string[];
};
type LibraryOptions = Source & {
  readonly libraryDirs?: readonly string[];
  readonly includes?: readonly string[];
  readonly deps?: readonly NativeLibrary[];
  /** Extra driver arguments after the selected files, e.g. -pthread. */
  readonly linkFlags?: readonly string[];
} & (
    | { readonly linkage: "static"; readonly files: NonEmpty<`${string}.a` | `${string}.lib`> }
    | {
        readonly linkage: "shared";
        readonly files: NonEmpty<`${string}.so` | `${string}.so.${string}` | `${string}.dylib`>;
      }
    | { readonly linkage: "import"; readonly files: NonEmpty<`${string}.lib` | `${string}.dll.a`> }
    | { readonly linkage: "sdk"; readonly files?: readonly LinkFile[] }
    | { readonly linkage: "headers"; readonly includes: NonEmpty<string>; readonly files?: never }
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

type LinkFile =
  | `${string}.a`
  | `${string}.lib`
  | `${string}.so`
  | `${string}.so.${string}`
  | `${string}.dylib`;
type Extract = {
  tool: string;
  args: readonly string[];
  srcs?: readonly string[];
  roots?: NonEmpty<string>;
};
export type PrebuiltSource = Checksum & {
  urls: NonEmpty<ArchiveUrl>;
} & (
    | { format: "zip" | "tar" | "tar.gz" | "tar.xz" | "tar.zst" | "deb"; extract?: never }
    | { format: "pkg" | "msi" | "exe" | "custom"; extract: Extract }
  );

export interface Runtime {
  directory?: string;
  /** Import filename patterns, including transitive libraries. */
  libraries?: readonly string[];
  /** Relative SDK directories mapped to globs for manually loaded modules. */
  plugins?: Readonly<Record<string, NonEmpty<string>>>;
  licenses?: readonly string[];
}

export interface Prebuilt {
  readonly name: string;
  readonly sdk: Artifact;
  readonly downloads: readonly Artifact[];
  /** Select one SDK file as a standalone artifact without using a host copy tool. */
  file(options: { name: string; path: string; visibility?: readonly Visibility[] }): Artifact;
  readonly library: NativeLibrary;
  readonly runtime: Runtime;
  readonly deps: readonly Prebuilt[];
}

export interface PrebuiltOptions {
  name: string;
  version: string;
  visibility?: readonly Visibility[];
  sources: Readonly<Record<string, PrebuiltSource | NonEmpty<PrebuiltSource>>>;
  stripPrefix?: string;
  includes?: readonly string[];
  libraryDirs?: readonly string[];
  pkgConfigDirs?: readonly string[];
  /** Replace this absolute prefix in .pc files with a pcfiledir-relative prefix. */
  relocatePrefix?: string;
  files?: readonly LinkFile[];
  linkFlags?: readonly string[];
  deps?: readonly Prebuilt[];
  runtime?: Runtime;
}

export function prebuilt<const T extends PrebuiltOptions>(
  options: Exact<PrebuiltOptions, T>,
): Prebuilt {
  const {
    name,
    version,
    sources,
    visibility,
    stripPrefix,
    relocatePrefix,
    includes = [],
    libraryDirs = [],
    pkgConfigDirs = [],
    files = [],
    linkFlags = [],
    deps = [],
    runtime = {},
  } = options;
  const selected = sources[target.triple];
  if (!selected) throw Error(name + ": no prebuilt source for " + target.triple);
  const parts: readonly PrebuiltSource[] = "urls" in selected ? [selected] : selected;
  const downloads: Artifact[] = [];
  const srcs: string[] = [];
  const layers = parts.map(({ format, extract, ...download }, i) => {
    const id = name + ".source-" + i;
    downloads.push(http.file({ ...download, name: id, out: id + "." + format }));
    if (extract?.srcs) srcs.push(...extract.srcs);
    return { format, extract };
  });
  const sdk = genRule({
    name,
    ...(visibility && { visibility }),
    tool: "anvix:sdk",
    srcs,
    deps: downloads,
    args: [
      JSON.stringify({
        version,
        triple: target.triple,
        layers,
        stripPrefix,
        relocatePrefix,
        pkgConfigDirs,
      }),
    ],
    out: "sdk/.anvix-sdk",
  });
  return {
    name,
    sdk,
    downloads,
    file({ name, path, visibility }) {
      return genRule({
        name,
        ...(visibility && { visibility }),
        tool: "anvix:sdk-file",
        args: [path],
        deps: [sdk],
        out: path.split("/").pop()!,
      });
    },
    runtime,
    deps,
    library: library({
      sdk,
      linkage: "sdk",
      includes,
      libraryDirs,
      pkgConfigDirs,
      files,
      linkFlags,
      deps: deps.map((d) => d.library),
    }),
  };
}

export const native = { library, sysroot, prebuilt };
