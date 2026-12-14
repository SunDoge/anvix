import { namedProvider, type Exact } from "./toolchain.ts";

export interface SystemOptions {
  readonly path?: `/${string}` | `${string}:/${string}` | `${string}:\\${string}` | `\\\\${string}`;
}
export type System = SystemOptions & { readonly kind: "system" };

export function system(): ReturnType<typeof namedProvider<System>>;
export function system<const T extends SystemOptions>(
  options: Exact<SystemOptions, T>,
): ReturnType<typeof namedProvider<System>>;
export function system(options: SystemOptions = {}) {
  return namedProvider({ ...options, kind: "system" });
}
