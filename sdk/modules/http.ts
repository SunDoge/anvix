import { genRule, type Visibility } from "anvix/core";
import { emit } from "anvix/internal";
import type { SourceOptions } from "./external.ts";
import type { ArchiveUrl, Checksum } from "./providers/archive.ts";
import type { Exact } from "./toolchain.ts";

export type HttpArchive = SourceOptions &
  Checksum & {
    readonly urls: readonly [ArchiveUrl, ...ArchiveUrl[]];
    readonly format?: "zip" | "tar.gz" | "tar" | "tar.xz" | "tar.zst" | "deb";
    readonly stripPrefix?: string;
  };

export const http = {
  file,
  archive<const T extends HttpArchive>(options: Exact<HttpArchive, T>) {
    const { name, patches, buildFile, stripPrefix, ...archive } = options;
    emit({
      kind: "external",
      name,
      patches,
      buildFile,
      source: { kind: "http", archive, stripPrefix },
    });
  },
};

export type HttpFile = Checksum & {
  readonly name: string;
  readonly urls: readonly [ArchiveUrl, ...ArchiveUrl[]];
  readonly out: string;
  readonly visibility?: readonly Visibility[];
};

export function file<const T extends HttpFile>(options: Exact<HttpFile, T>) {
  const { name, out, visibility, ...download } = options;
  return genRule({
    name,
    out,
    ...(visibility && { visibility }),
    tool: "anvix:download",
    args: [JSON.stringify({ ...download, format: "binary" })],
  });
}
