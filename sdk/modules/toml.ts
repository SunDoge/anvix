import { native } from "anvix/internal";

/** Read a package-relative file tracked by graph analysis. */
export function readToml(path: string): unknown;
export function readToml<T>(path: string, decode: (value: unknown) => T): T;
export function readToml(path: string, decode?: (value: unknown) => unknown): unknown {
  const value = native.readToml(path);
  return decode ? decode(value) : value;
}
