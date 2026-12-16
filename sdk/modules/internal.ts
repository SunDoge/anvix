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
  else send(value);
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
