import { namedProvider, type Exact } from "../toolchain.ts";

export type Checksum =
  | { readonly sha256: string; readonly blake3?: never; readonly integrity?: never }
  | { readonly blake3: string; readonly sha256?: never; readonly integrity?: never }
  | { readonly integrity: `sha384-${string}`; readonly sha256?: never; readonly blake3?: never };

export type ArchiveUrl = `${"https" | "http" | "file"}://${string}`;
export type ArchiveOptions = Checksum & {
  readonly urls: readonly [ArchiveUrl, ...ArchiveUrl[]];
  readonly executable: string;
  readonly format?: "zip" | "tar.gz" | "tar" | "tar.xz" | "tar.zst" | "deb" | "binary";
};
export type ArchiveProvider = ArchiveOptions & { readonly kind: "archive" };

export function archive<const T extends ArchiveOptions>(options: Exact<ArchiveOptions, T>) {
  return namedProvider({ ...options, kind: "archive" });
}
