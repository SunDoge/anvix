import { externalGlob } from "anvix/internal";
import type { Label } from "anvix/core";

export interface SourceOptions {
  readonly name: string;
  readonly buildFile?: boolean;
  readonly patches?: readonly string[];
}

export function external(name: string) {
  if (!/^[a-zA-Z0-9._+-]+$/.test(name) || name === "." || name === "..") {
    throw Error("invalid external source name " + name);
  }
  const root = `@external/${name}`;
  const path = (file: string) => `${root}/${file}`;
  return {
    root,
    path,
    target(label: `:${string}` | `//${string}:${string}`): Label {
      const suffix = label.startsWith("//") ? label.slice(2) : label;
      return `//.anvix/external/by-name/${name}${suffix.startsWith(":") ? "" : "/"}${suffix}` as Label;
    },
    glob(include: readonly string[], exclude: readonly string[] = []) {
      return externalGlob(name, include, exclude).map(path);
    },
  };
}
