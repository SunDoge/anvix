// Build-time modules, separate from the application's package manager.
export interface NpmOptions {
  readonly name: string;
  readonly version: `${bigint}.${bigint}.${bigint}` | `${bigint}.${bigint}.${bigint}-${string}`;
  readonly registry?: string;
  /** Type-only imports in the root declaration. QuickJS has no DOM constructors. */
  readonly opaqueTypes?: readonly ("Blob" | "File")[];
}

export interface NpmDependency extends NpmOptions {
  readonly kind: "npm";
}

export function npm(options: NpmOptions): NpmDependency {
  return { ...options, kind: "npm" };
}

// Nominal names for unused web APIs mentioned by third-party declarations.
// No global types, runtime constructors or fictitious browser methods.
export interface Blob {
  readonly __anvixBlob: unique symbol;
}
export interface File extends Blob {
  readonly __anvixFile: unique symbol;
}
