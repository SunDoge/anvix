import type { SourceOptions } from "./external.ts";
import type { Exact } from "./toolchain.ts";

export interface GitRepository extends SourceOptions {
  readonly url: `${"https" | "http" | "ssh" | "file"}://${string}`;
  readonly commit: string;
  readonly submodules?: "recursive";
}

export const git = {
  repository<const T extends GitRepository>(options: Exact<GitRepository, T>) {
    const { name, patches, ...source } = options;
    __emit({ kind: "external", name, patches, source: { ...source, kind: "git" } });
  },
};
