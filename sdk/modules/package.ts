import type { Prebuilt, Runtime } from "./native.ts";
import type { GlibcVersion } from "./zig.ts";
import type { NativeService } from "anvix/windows";
import { genRule, type Artifact, type Visibility, type Source, type Dependency } from "anvix/core";
import { target } from "anvix/platform";

/** Destinations are relative to the archive or install root. */
export interface Layout {
  readonly name: string;
  readonly out?: string;
  readonly visibility?: readonly Visibility[];
  readonly files?: Readonly<Record<string, Source>>;
  /** Include the files beside a generated marker, excluding the marker itself. */
  readonly tree?: Dependency;
  readonly treePrefix?: string;
}
export type ArchiveOptions = Layout & {
  format?: "tar.gz" | "tar.xz" | "zip";
  prefix?: string;
};
export type DebOptions = Layout & {
  package: string;
  version: string;
  maintainer: string;
  description: string;
  depends?: readonly string[];
};
export type MsiOptions = Layout & {
  product: string;
  version: string;
  manufacturer: string;
  upgradeCode: string;
  services?: readonly NativeService[];
};
export type MacAppOptions = Layout & {
  product: string;
  version: string;
  identifier: string;
  executable: string;
};

function pack(options: Layout, format: string, metadata: object, script?: Source) {
  const extension = format === "nsis" ? "exe" : format;
  const {
    name,
    out = `${name}-${target.triple}.${extension}`,
    visibility,
    files = {},
    tree,
    treePrefix,
  } = options;
  if (format !== "bundle") {
    if (out.includes("/") || out.includes("\\") || /[\r\n]/.test(out))
      throw Error("expected a package filename");
    if (!out.endsWith("." + extension)) throw Error("expected ." + extension + " output");
  }
  if (treePrefix && !tree) throw Error("treePrefix requires a tree");
  const paths = Object.keys(files).sort();
  const srcs = paths.map((path) => files[path]!);
  if (tree) srcs.push(tree);
  if (!srcs.length) throw Error("empty package " + name);
  if (script !== undefined) srcs.push(script);
  return genRule({
    name,
    out: format === "bundle" ? "bundle/.ready" : out,
    srcs,
    ...(visibility && { visibility }),
    tool: format === "bundle" ? "anvix:bundle" : "anvix:package",
    args: [JSON.stringify({ format, arch: target.arch, paths, treePrefix, ...metadata })],
  });
}

export function archive(options: ArchiveOptions) {
  const format = options.format ?? (target.os === "windows" ? "zip" : "tar.gz");
  return pack(options, format, {
    prefix: options.prefix,
    ...(format === "zip" && target.os === "windows" && { windows: true }),
  });
}

export function deb(options: DebOptions) {
  const { package: pkg, version, maintainer, description, depends } = options;
  return pack(options, "deb", { package: pkg, version, maintainer, description, depends });
}

export type NsisOptions = Layout & {
  /** Tracked .nsi source, compiled by the host makensis. */
  readonly script: Source;
  readonly defines?: Readonly<Record<string, string>>;
};

export function nsis(options: NsisOptions) {
  return pack(options, "nsis", { defines: options.defines ?? {} }, options.script);
}

export function msi(options: MsiOptions) {
  const { product, version, manufacturer, upgradeCode, services } = options;
  return pack(options, "msi", { product, version, manufacturer, upgradeCode, services });
}

function macMetadata({ product, version, identifier, executable }: MacAppOptions) {
  return { app: { product, version, identifier, executable } };
}

/** Build an unsigned .app in a ZIP. Files are relative to Contents. */
export function macApp(options: MacAppOptions) {
  return pack(options, "zip", macMetadata(options));
}

export type MacBundle = Artifact & { readonly product: string };

/** Stage an app for signing or reuse as an archive tree. */
export function macBundle(options: Omit<MacAppOptions, "out">): MacBundle {
  return { ...pack(options, "bundle", macMetadata(options)), product: options.product };
}

type BundleDisk = Pick<Layout, "name" | "out" | "visibility"> & { bundle: MacBundle };

/** Build a disk image from a prepared bundle or a fresh application layout. */
export function dmg(options: MacAppOptions | BundleDisk) {
  if ("bundle" in options) {
    const { bundle, ...layout } = options;
    return pack({ ...layout, tree: bundle }, "dmg", { product: bundle.product });
  }
  return pack(options, "dmg", macMetadata(options));
}

export interface LibraryPolicy {
  readonly bundle?: Readonly<
    Record<
      string,
      {
        readonly sdk: Dependency;
        /** Relative to the SDK marker. Defaults to lib on Unix and bin on Windows. */
        readonly directory?: string;
        readonly patterns: readonly string[];
        /** Require at least one import for each pattern in this group. */
        readonly required?: boolean;
      }
    >
  >;
  readonly system?: readonly string[];
  readonly exclude?: readonly string[];
  /** Reject imports outside the declared groups (default true). */
  readonly strict?: boolean;
}

export interface AppOptions {
  readonly runtimeDeps?: readonly Prebuilt[];
  readonly name: string;
  readonly binary: Dependency;
  readonly executable: string;
  readonly visibility?: readonly Visibility[];
  readonly linux?: { maxGlibc?: GlibcVersion; libraries: LibraryPolicy; patchelf?: Dependency };
  readonly macos?: { libraries: LibraryPolicy; installNameTool?: Dependency };
  readonly windows?: { libraries: LibraryPolicy };
}

/** Stage an executable and its transitive runtime imports for use as a package tree. */
export function app(options: AppOptions) {
  const { os } = target;
  const { name, binary, executable, visibility } = options;
  const libraries = (
    os === "linux"
      ? options.linux
      : os === "macos"
        ? options.macos
        : os === "windows"
          ? options.windows
          : undefined
  )?.libraries;
  if (!libraries) throw Error("missing app library policy for " + os);
  const { bundle = {}, system = [], exclude = [], strict = true } = libraries;
  const deps: Dependency[] = [binary];
  const groups: {
    id: string;
    directory: string;
    patterns: readonly string[];
    required: boolean;
    plugins?: Runtime["plugins"];
    licenses?: Runtime["licenses"];
  }[] = Object.keys(bundle)
    .sort()
    .map((id) => {
      const {
        sdk,
        directory = os === "windows" ? "bin" : "lib",
        patterns,
        required = false,
      } = bundle[id]!;
      deps.push(sdk);
      return { id, directory, patterns, required };
    });
  const seen = new Set<string>();
  function add(sdk: Prebuilt) {
    if (seen.has(sdk.sdk.label)) return;
    seen.add(sdk.sdk.label);
    const {
      directory = os === "windows" ? "bin" : "lib",
      libraries = [],
      plugins = {},
      licenses = [],
    } = sdk.runtime;
    if (libraries.length || Object.keys(plugins).length || licenses.length) {
      groups.push({
        id: sdk.name,
        directory,
        patterns: libraries,
        plugins,
        licenses,
        required: false,
      });
      deps.push(sdk.sdk);
    }
    for (const dep of sdk.deps) add(dep);
  }
  for (const sdk of options.runtimeDeps ?? []) add(sdk);
  const patch =
    os === "linux"
      ? options.linux?.patchelf
      : os === "macos"
        ? options.macos?.installNameTool
        : undefined;
  if (patch) deps.push(patch);
  return genRule({
    name,
    deps,
    ...(visibility && { visibility }),
    tool: "anvix:app",
    out: "app/.ready",
    args: [
      JSON.stringify({
        os,
        executable,
        groups,
        system,
        exclude,
        strict,
        pinned: !!patch,
        maxGlibc: os === "linux" ? options.linux?.maxGlibc : undefined,
      }),
    ],
  });
}

/** Strip into a separate artifact. Select a tool that supports the target binary format. */
export interface StripOptions {
  name: string;
  input: Dependency;
  out: string;
  provider: "gnu" | "llvm";
  mode: "debug" | "unneeded" | "all";
  /** Override the executable, e.g. a target-prefixed GNU strip or versioned llvm-strip. */
  tool?: string;
  visibility?: readonly Visibility[];
  package?: boolean;
}

export function strip(options: StripOptions): Artifact {
  const { name, input, out, provider, mode, visibility } = options;
  const tool = options.tool ?? (provider === "llvm" ? "llvm-strip" : "strip");
  if (!tool || tool.startsWith("anvix:")) throw Error("invalid strip tool");
  return genRule({
    name,
    tool,
    out,
    deps: [input],
    args: ["--strip-" + mode, "-o", "{out}", "--", "{dep:0}"],
    ...(visibility && { visibility }),
    ...(options.package && { package: true }),
  });
}
