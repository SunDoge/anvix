import { genRule, toolBuild } from "./core.ts";
import type { Artifact, BuildStep, Target, ToolCommand } from "./core.ts";
import type { Exact } from "./toolchain.ts";

export interface ImageOptions extends Target {
  after?: ToolCommand["after"];
  context?: string;
  dockerfile?: string | Artifact;
  contexts?: Readonly<Record<string, string | { directoryOf: Artifact }>>;
  tag: string;
  target?: string;
  platform?: `${string}/${string}`;
  builder?: string;
  buildArgs?: Readonly<Record<string, string>>;
  labels?: Readonly<Record<string, string>>;
  pull?: boolean;
  noCache?: boolean;
}

export interface LocalImage extends BuildStep {
  readonly tag: string;
}

export interface ArchiveOptions extends ImageOptions {
  format: "docker" | "oci";
  out: string;
}

export function file(options: Pick<Target, "name" | "visibility"> & { content: string }): Artifact {
  const { content, ...target } = options;
  return genRule({ ...target, tool: "anvix:write-file", args: [content], out: "Dockerfile" });
}

function local(path: string): string {
  if (!path || path === "-" || /^[/\\]|[:\0\r\n]|(^|[/\\])\.\.([/\\]|$)/.test(path))
    throw Error("expected a package-relative Docker path: " + path);
  return path.startsWith("-") ? "./" + path : path;
}

function command(options: ImageOptions, output: string[]): ToolCommand {
  const { name, visibility, srcs, after, tag, builder, target, platform, dockerfile } = options;
  if (!tag || tag.startsWith("-")) throw Error("invalid Docker image tag: " + tag);
  const deps = [...(options.deps ?? [])];
  const args: (string | Artifact)[] = ["buildx", "build", ...output, "--tag", tag];
  if (builder !== undefined) args.push("--builder", builder);
  if (target !== undefined) args.push("--target", target);
  if (platform !== undefined) args.push("--platform", platform);
  if (dockerfile !== undefined)
    args.push("--file", typeof dockerfile === "string" ? local(dockerfile) : dockerfile);
  if (options.pull) args.push("--pull");
  if (options.noCache) args.push("--no-cache");
  function pairs(flag: string, values: Readonly<Record<string, string>> = {}) {
    for (const key of Object.keys(values).sort()) {
      if (!key || key.includes("=")) throw Error("invalid " + flag + " key: " + key);
      args.push(flag, key + "=" + values[key]);
    }
  }
  pairs("--build-arg", options.buildArgs);
  pairs("--label", options.labels);
  const contexts = options.contexts ?? {};
  for (const key of Object.keys(contexts).sort()) {
    if (!/^[a-z0-9][a-z0-9_.-]*$/.test(key)) throw Error("invalid Docker context name: " + key);
    const value = contexts[key]!;
    const path = typeof value === "string" ? local(value) : "{depdir:" + deps.length + "}";
    if (typeof value !== "string") deps.push(value.directoryOf);
    args.push("--build-context", key + "=" + path);
  }
  args.push(local(options.context ?? "."));
  return {
    name,
    ...(visibility && { visibility }),
    ...(srcs && { srcs }),
    ...(after && { after }),
    deps,
    tool: "docker",
    args,
  };
}

// BuildKit owns layer reuse. A cached Anvix result cannot prove a local tag still exists.
export function build<const T extends ImageOptions>(options: Exact<ImageOptions, T>): LocalImage {
  return { ...toolBuild(command(options, ["--load"])), tag: options.tag };
}

export function save(
  options: Pick<Target, "name" | "visibility"> & { image: LocalImage; out: string },
): Artifact {
  const { image, name, out, visibility } = options;
  return toolBuild({
    name,
    ...(visibility && { visibility }),
    after: [image],
    tool: "docker",
    args: ["image", "save", "--output", "{out}", image.tag],
    out,
    package: true,
  });
}

export function archive<const T extends ArchiveOptions>(
  options: Exact<ArchiveOptions, T>,
): Artifact {
  if (/[,"]/.test(options.out)) throw Error("invalid Docker export filename: " + options.out);
  return toolBuild({
    ...command(options, ["--output", "type=" + options.format + ",dest={out}"]),
    out: options.out,
    package: true,
  });
}

export const docker = { file, build, save, archive };
