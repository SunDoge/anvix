import { emit } from "anvix/internal";
import type { SourceOptions } from "./external.ts";
import type { ArchiveUrl, Checksum } from "./providers/archive.ts";
import type { Exact } from "./toolchain.ts";

export type HttpArchive = SourceOptions &
  Checksum & {
    readonly urls: readonly [ArchiveUrl, ...ArchiveUrl[]];
    readonly format?: "zip" | "tar.gz" | "tar";
    readonly stripPrefix?: string;
  };

export const http = {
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
