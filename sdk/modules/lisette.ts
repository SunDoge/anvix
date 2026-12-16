import { emit } from "anvix/internal";
import { host } from "anvix/platform";
import { toolBuild, commandTest, glob, type Target } from "anvix/core";
import { mise, type Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Exact, Version } from "./toolchain.ts";

// Lisette projects compile in place. The Go linker writes directly to the
// Anvix staging directory, leaving Lisette's own default binary untouched.
type LisetteOptions = Target & {
  env?: Readonly<Record<string, string>>;
};
type LisettePlatform = `${string}/${string}`;
type LisetteBuildOptions = LisetteOptions & {
  target?: LisettePlatform;
  goFlags?: readonly string[];
};

function __lisetteProject({
  srcs = ["lisette.toml", ...glob(["src/**/*.lis"])],
  ...options
}: LisetteOptions) {
  return { ...options, srcs, tool: "lis" };
}

// --go-flags is a single POSIX word list, even when no shell is involved.
function __lisetteFlags(flags: readonly string[], binary: boolean) {
  const words = flags.map((flag) => {
    if (/^--?o(=|$)/.test(flag)) throw Error("Lisette output is managed by Anvix");
    return "'" + flag.replaceAll("'", "'\\''") + "'";
  });
  if (binary) words.push("-o", "{out:posix}");
  return words.length ? ["--go-flags", words.join(" ")] : [];
}

function __lisetteBuild(
  { target, goFlags = [], ...options }: LisetteBuildOptions,
  binary: boolean,
) {
  const args = ["build", "."];
  if (target) args.push("--target", target);
  args.push(...__lisetteFlags(goFlags, binary));
  return { ...__lisetteProject(options), args };
}

function lisetteBinary(options: LisetteBuildOptions) {
  const windows = options.target ? options.target.startsWith("windows/") : host.os === "windows";
  return toolBuild({
    ...__lisetteBuild(options, true),
    out: windows && !options.name.endsWith(".exe") ? options.name + ".exe" : options.name,
    executable: true,
  });
}

function lisetteLibrary(options: LisetteBuildOptions) {
  toolBuild(__lisetteBuild(options, false));
}

function lisetteCheck({
  target,
  denyWarnings,
  ...options
}: LisetteOptions & {
  target?: LisettePlatform;
  denyWarnings?: boolean;
}) {
  const args = ["check", "."];
  if (target) args.push("--target", target);
  if (denyWarnings) args.push("--deny", "warnings");
  commandTest({ ...__lisetteProject(options), args });
}

function lisetteTest({
  filter,
  goFlags = [],
  ...options
}: LisetteOptions & {
  filter?: string;
  goFlags?: readonly string[];
}) {
  const args = ["test", "."];
  if (filter) args.push("--filter", filter);
  commandTest({ ...__lisetteProject(options), args: [...args, ...__lisetteFlags(goFlags, false)] });
}

export type LisetteToolchainOptions = {
  readonly version: Version;
  readonly provider?: Mise | System | ArchiveProvider;
};

export const binary = lisetteBinary;
export const library = lisetteLibrary;
export const check = lisetteCheck;
export const test = lisetteTest;

export const lisette = {
  toolchain<const T extends LisetteToolchainOptions>(options: Exact<LisetteToolchainOptions, T>) {
    const { version, provider = mise() } = options;
    emit({
      kind: "toolchain",
      name: "lis",
      version,
      provider: provider.kind === "mise" ? { package: "lisette", ...provider } : provider,
    });
  },
  binary,
  library,
  check,
  test,
};
