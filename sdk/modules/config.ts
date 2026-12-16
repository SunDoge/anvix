import { reference, defaultVisibility, type Label, type Visibility } from "anvix/core";
import { config, target } from "anvix/platform";
import { emit, readSetting } from "anvix/internal";

function currentValues() {
  return {
    os: target.os,
    arch: target.arch,
    abi: target.abi,
    target: config.cross ? target.triple : undefined,
    profile: config.profile,
    cross: config.cross,
    zig: config.zig,
  };
}
export interface ConfigValues {
  readonly os?: string;
  readonly arch?: string;
  readonly abi?: string;
  readonly target?: string;
  readonly profile?: "release" | "debug";
  readonly cross?: boolean;
  readonly zig?: boolean;
}
interface Condition {
  readonly values: ConfigValues;
  readonly matches: boolean;
}

const contexts = new WeakMap<object, Map<string, Condition>>();
function conditions() {
  let settings = contexts.get(config);
  if (!settings) contexts.set(config, (settings = new Map()));
  return settings;
}

export function configSetting<const N extends string>({
  name,
  values,
  visibility,
}: {
  name: N;
  values: ConfigValues;
  visibility?: readonly Visibility[];
}): `:${N}` {
  const settings = conditions();
  const current = currentValues();
  const label = `:${name}` as const;
  if (settings.has(label)) throw Error("duplicate configSetting " + label);
  const keys = Object.keys(values) as (keyof ConfigValues)[];
  if (!keys.length || keys.some((key) => !Object.hasOwn(current, key)))
    throw Error("invalid configSetting " + label);
  const matches = keys.every((key) => current[key] === values[key]);
  settings.set(label, { values: { ...values }, matches });
  settings.set(`//${config.package}${label}`, settings.get(label)!);
  emit({
    kind: "config_setting",
    name,
    values,
    matches,
    visibility: (visibility ?? defaultVisibility())?.map(reference),
  });
  return label;
}

export function select<const T extends Record<string, unknown>>(
  cases: T & Record<Exclude<keyof T, Label>, never>,
): T[keyof T] {
  const settings = conditions();
  const fallback = "//conditions:default";
  const matches: string[] = [];
  for (const key of Object.keys(cases)) {
    if (key === fallback) continue;
    const resolved = reference(key);
    if (resolved !== key && settings.has(resolved)) settings.set(key, settings.get(resolved)!);
    if (
      !settings.has(key) &&
      resolved.startsWith("//") &&
      !resolved.startsWith(`//${config.package}:`)
    ) {
      settings.set(key, JSON.parse(readSetting(resolved)) as Condition);
    }
    const condition = settings.get(key);
    if (!condition) throw Error("unknown configSetting " + key);
    if (condition.matches) matches.push(key);
  }
  if (!matches.length) {
    if (!Object.hasOwn(cases, fallback)) throw Error("select has no matching condition or default");
    return cases[fallback as keyof T];
  }
  // A matching strict superset of constraints specializes the broader case.
  const best = matches.filter(
    (key) =>
      !matches.some((other) => {
        const a = settings.get(key)!.values;
        const b = settings.get(other)!.values;
        return (
          Object.keys(a).length < Object.keys(b).length &&
          Object.keys(a).every((k) => Object.hasOwn(b, k))
        );
      }),
  );
  const value = cases[best[0]! as keyof T];
  if (best.some((key) => JSON.stringify(cases[key]) !== JSON.stringify(value))) {
    throw Error("ambiguous select: " + best.join(", "));
  }
  return value;
}
