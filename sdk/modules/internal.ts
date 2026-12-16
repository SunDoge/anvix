// Native callbacks exist only while the runtime instantiates this module.
declare function __emit(value: object): void;
declare function __glob(include: readonly string[], exclude: readonly string[]): string[];
declare function __externalGlob(
  name: string,
  include: readonly string[],
  exclude: readonly string[],
): string[];

declare function __readSetting(label: string): string;
export const emit = __emit;
export const globFiles = __glob;
export const externalGlob = __externalGlob;
export const readSetting = __readSetting;
