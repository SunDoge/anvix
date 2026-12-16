import { remoteCache, type RemoteCacheOptions } from "anvix/workspace";
import type { Exact } from "../toolchain.ts";

export interface ReapiOptions extends RemoteCacheOptions {
  readonly url: `grpc${"" | "s"}://${string}`;
}
export function reapi<const T extends ReapiOptions>(options: Exact<ReapiOptions, T>) {
  return remoteCache(options.url, options.compression);
}
