import { remoteCache, type RemoteCacheOptions } from "anvix/workspace";
import type { Exact } from "../toolchain.ts";

export interface HttpOptions extends RemoteCacheOptions {
  readonly url: `http${"" | "s"}://${string}`;
}
export function http<const T extends HttpOptions>(options: Exact<HttpOptions, T>) {
  return remoteCache(options.url, options.compression);
}
