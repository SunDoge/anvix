import { namedProvider, type Exact } from "./toolchain.ts";

export interface MiseOptions {
  readonly package?: string;
}
export type Mise = MiseOptions & { readonly kind: "mise" };

export function mise(): ReturnType<typeof namedProvider<Mise>>;
export function mise<const T extends MiseOptions>(
  options: Exact<MiseOptions, T>,
): ReturnType<typeof namedProvider<Mise>>;
export function mise(options: MiseOptions = {}) {
  return namedProvider({ ...options, kind: "mise" });
}
