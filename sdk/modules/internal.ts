// Native callbacks exist only while the runtime instantiates this module.
declare function __emit(value: object): void;
declare function __glob(include: readonly string[], exclude: readonly string[]): string[];
declare function __externalGlob(
  name: string,
  include: readonly string[],
  exclude: readonly string[],
): string[];

declare function __readSetting(label: string): string;
const send = __emit;
let recording: object[] | undefined;
export function emit(value: object) {
  if (recording) recording.push(value);
  else {
    flushCommands();
    send(value);
  }
}
export const globFiles = __glob;
export const externalGlob = __externalGlob;
export const readSetting = __readSetting;

import type { Configuration, Platform } from "anvix/platform";
declare const __anvixContext: { host: Platform; target: Platform; config: Configuration };
declare function __describeTarget(triple: string): Platform;
const describeTarget = __describeTarget;
export const host = Object.freeze(__anvixContext.host);
export let target = Object.freeze(__anvixContext.target);
export let config = Object.freeze(__anvixContext.config);

export function capture(triple: string | undefined, build: () => unknown) {
  if (recording) throw Error("Cannot nest analyze calls");
  const previous = { target, config };
  const items: object[] = [];
  try {
    if (triple !== undefined) target = Object.freeze(describeTarget(triple));
    config = Object.freeze({ ...config, cross: triple !== undefined || config.cross });
    recording = items;
    if (build() instanceof Promise) throw Error("analyze requires a synchronous callback");
    return items;
  } finally {
    target = previous.target;
    config = previous.config;
    recording = undefined;
  }
}

// The index buffer is borrowed synchronously. Reset the dictionary after
// each batch so the VM never retains strings from previous batches.
declare const __commandBuffer: () => Uint32Array;
const allocate = typeof __commandBuffer === "function" ? __commandBuffer : undefined;
declare const __emitCommands:
  | ((words: Uint32Array, used: number, strings: string[], ascii: boolean) => void)
  | undefined;
const sendCommands = typeof __emitCommands === "function" ? __emitCommands : undefined;
let words: Uint32Array | undefined;
let used = 0;
let ascii = true;
const nonAscii = /[\u0080-\uffff]/;
const strings: string[] = [];
const ids = new Map<string, number>();

function intern(value: string): number {
  const existing = ids.get(value);
  if (existing !== undefined) return existing;
  if (ascii && nonAscii.test(value)) ascii = false;
  const id = strings.length;
  ids.set(value, id);
  strings.push(value);
  return id;
}

export function flushCommands() {
  if (!used || !words || !sendCommands) return;
  sendCommands(words, used, strings, ascii);
  ascii = true;
  used = 0;
  ids.clear();
  strings.length = 0;
}

// The high bit distinguishes a native declaration slot from a dictionary ID.
// Only packed commands occupy slots, including across intervening JSON rules.
const handleBase = 0x80000000;
const maxHandle = 0xffffffff;
let nextHandle = handleBase;

function checkHandleCapacity(): void {
  if (nextHandle > maxHandle)
    throw new RangeError("too many packed targets in one BUILD.ts evaluation");
}

const headerWords = 6;
const targetHeaderWords = 3;

export function canBatchCommand(items: number, short = false): boolean {
  if (recording || !sendCommands || !allocate) return false;
  return (short ? targetHeaderWords : headerWords) + items <= (words ??= allocate()).length;
}

export function batchCommand(
  name: string,
  tool: string,
  out: string,
  args: readonly string[],
  sources: number,
  items: readonly (string | number)[],
): number | undefined {
  const buffer = words;
  const size = headerWords + args.length + items.length;
  if (!buffer || recording || size > buffer.length) return;
  checkHandleCapacity();
  if (used + size > buffer.length) flushCommands();
  let i = used;
  buffer[i++] = intern(name);
  buffer[i++] = intern(tool);
  buffer[i++] = intern(out);
  buffer[i++] = args.length;
  buffer[i++] = sources;
  buffer[i++] = items.length - sources;
  for (let j = 0; j < args.length; j++) buffer[i++] = intern(args[j]!);
  for (let j = 0; j < items.length; j++) {
    const value = items[j]!;
    buffer[i++] = typeof value === "number" ? value : intern(value);
  }
  used = i;
  return nextHandle++;
}

// tsrs resolves these members at emit time. No runtime enum object or
// string-to-code lookup crosses the SDK boundary.
export const enum TargetTag {
  Filegroup = 0x80000000,
  Alias = 0x80000001,
}

export function batchTarget(
  tag: TargetTag,
  name: string,
  refs: readonly (string | number)[],
): number | undefined {
  const buffer = words;
  const size = targetHeaderWords + refs.length;
  if (!buffer || recording || size > buffer.length) return;
  checkHandleCapacity();
  if (used + size > buffer.length) flushCommands();
  buffer[used++] = tag;
  buffer[used++] = intern(name);
  buffer[used++] = refs.length;
  for (let i = 0; i < refs.length; i++) {
    const ref = refs[i]!;
    buffer[used++] = typeof ref === "number" ? ref : intern(ref);
  }
  return nextHandle++;
}

declare const __anvixNative: {
  inputJson(): unknown;
  readJson(path: string): unknown;
  readToml(path: string): unknown;
  join(...parts: string[]): string;
  normalize(path: string): string;
  dirname(path: string): string;
  basename(path: string): string;
  extname(path: string): string;
  relative(from: string, to: string): string;
  compare(a: string, b: string): -1 | 0 | 1;
  satisfies(version: string, requirement: string): boolean;
  blake3(input: string | Uint8Array): string;
  sha256(input: string | Uint8Array): string;
  sha512(input: string | Uint8Array): string;
};
export const native = Object.freeze(__anvixNative);
