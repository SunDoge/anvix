import type { Exact } from "../toolchain.ts";

export interface HttpOptions extends RemoteCacheOptions {
  readonly url: `http${"" | "s"}://${string}`;
}
export function http<const T extends HttpOptions>(options: Exact<HttpOptions, T>) {
  return __remoteCache(options.url, options.compression);
}
