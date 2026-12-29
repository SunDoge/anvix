import { native } from "anvix/internal";

/** Read a package-relative file tracked by graph analysis. */
export function readJson(path: string): unknown;
export function readJson<T>(path: string, decode: (value: unknown) => T): T;
export function readJson(path: string, decode?: (value: unknown) => unknown): unknown {
  const value = native.readJson(path);
  return decode ? decode(value) : value;
}

/** Read this invocation's --input object. Validate it with a decoder before use. */
export function inputJson(): unknown;
export function inputJson<T>(decode: (value: unknown) => T): T;
export function inputJson(decode?: (value: unknown) => unknown): unknown {
  const value = native.inputJson();
  return decode ? decode(value) : value;
}
