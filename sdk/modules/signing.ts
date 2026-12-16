import { genRule, type Target, type Source, type Artifact } from "anvix/core";
import type { MacBundle } from "./package.ts";
import type { Exact } from "./toolchain.ts";

type Gpg = { readonly fingerprint: string; readonly armor?: boolean };
type CodeSign = {
  readonly identity: string;
  readonly hardenedRuntime?: boolean;
  readonly timestamp?: boolean;
  readonly entitlements?: Source;
};
type SignTool = { readonly thumbprint: string; readonly timestampUrl?: `https://${string}` };

export function gpg<const T extends Gpg>(options: Exact<Gpg, T>) {
  return { ...options, kind: "gpg" } as const;
}

export function codesign<const T extends CodeSign>(options: Exact<CodeSign, T>) {
  return { ...options, kind: "codesign" } as const;
}

export function signtool<const T extends SignTool>(options: Exact<SignTool, T>) {
  return { ...options, kind: "signtool" } as const;
}

type Base = Pick<Target, "name" | "visibility">;
type FileSigning = Base & {
  input: string | (Artifact & { product?: never });
  out: string;
  signer: ReturnType<typeof gpg | typeof codesign | typeof signtool>;
};
type BundleSigning = Base & {
  input: MacBundle;
  signer: ReturnType<typeof codesign>;
  out?: never;
};

export function sign(options: BundleSigning): MacBundle;
export function sign(options: FileSigning): Artifact;
export function sign(options: FileSigning | BundleSigning): Artifact | MacBundle {
  const { name, visibility, input, signer, out } = options;
  const bundle = typeof input === "object" && "product" in input ? input.product : undefined;
  const srcs: Source[] = [input];
  let spec;
  if (signer.kind === "codesign") {
    const { entitlements, ...settings } = signer;
    if (entitlements !== undefined) srcs.push(entitlements);
    spec = settings;
  } else {
    spec = signer;
  }
  const artifact = genRule({
    name,
    ...(visibility && { visibility }),
    srcs,
    out: out ?? "bundle/.ready",
    tool: bundle === undefined ? "anvix:sign" : "anvix:sign-bundle",
    args: [JSON.stringify({ signer: spec, bundle })],
  });
  return bundle === undefined ? artifact : { ...artifact, product: bundle };
}
