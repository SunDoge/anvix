import { native } from "anvix/internal";

/** Read a package-relative file tracked by graph analysis. */
export function readJson(path: string): unknown;
export function readJson<T>(path: string, decode: (value: unknown) => T): T;
export function readJson(path: string, decode?: (value: unknown) => unknown): unknown {
  const value = native.readJson(path);
  return decode ? decode(value) : value;
}
