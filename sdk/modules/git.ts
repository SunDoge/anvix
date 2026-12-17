import { emit } from "anvix/internal";
import type { SourceOptions } from "./external.ts";
import type { Exact } from "./toolchain.ts";

type GitUrl = `${"https" | "http" | "ssh" | "file"}://${string}`;

type Revision =
  | { readonly commit: string; readonly branch?: never; readonly tag?: never }
  | { readonly branch: string; readonly tag?: never; readonly commit?: never }
  | { readonly tag: string; readonly branch?: never; readonly commit?: never };

export type GitRepository = SourceOptions &
  Revision & {
    readonly url: GitUrl;
    /** Separate destination for pushes from an editable vendor checkout. */
    readonly pushUrl?: GitUrl;
    readonly submodules?: "recursive";
    readonly sparse?: readonly [string, ...string[]];
    readonly lfs?: boolean;
    readonly symlinks?: "copy";
  };

export const git = {
  repository<const T extends GitRepository>(options: Exact<GitRepository, T>) {
    const { name, patches, buildFile, ...source } = options;
    emit({ kind: "external", name, patches, buildFile, source: { ...source, kind: "git" } });
  },
};
