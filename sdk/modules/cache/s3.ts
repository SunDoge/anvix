import { remoteCache, type RemoteCacheOptions } from "anvix/workspace";
import type { Exact } from "../toolchain.ts";

export interface S3Options extends RemoteCacheOptions {
  readonly bucket: string;
  readonly prefix?: string;
}
export function s3<const T extends S3Options>(options: Exact<S3Options, T>) {
  const { bucket, prefix, compression } = options;
  if (!bucket || bucket.includes("/")) throw Error("invalid cache bucket");
  return remoteCache(`s3://${bucket}${prefix ? "/" + prefix : ""}`, compression);
}
