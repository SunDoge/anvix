export interface SourceOptions {
  readonly name: string;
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
    glob(include: readonly string[], exclude: readonly string[] = []) {
      return __externalGlob(name, include, exclude).map(path);
    },
  };
}
