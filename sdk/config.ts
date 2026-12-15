// Evaluated for every build configuration, including the host tool graph.
declare const __release: boolean;
declare const __zig: boolean;
declare const __package: string;
declare function __readSetting(label: string): string;

interface ConfigValues {
  readonly os?: string;
  readonly arch?: string;
  readonly target?: string;
  readonly profile?: "release" | "debug";
  readonly cross?: boolean;
  readonly zig?: boolean;
}
interface Condition {
  readonly values: ConfigValues;
  readonly matches: boolean;
}
const __settings = new Map<string, Condition>();

function configSetting<const N extends string>({
  name,
  values,
  visibility,
}: {
  name: N;
  values: ConfigValues;
  visibility?: readonly Visibility[];
}): `:${N}` {
  const label = `:${name}` as const;
  if (__settings.has(label)) throw Error("duplicate configSetting " + label);
  const parts = __target?.split("-") ?? [];
  const os =
    parts.includes("android") || parts.includes("androideabi")
      ? "android"
      : parts.includes("darwin")
        ? "macos"
        : (parts.find((p) =>
            ["linux", "windows", "ios", "freebsd", "netbsd", "openbsd", "macos", "none"].includes(
              p,
            ),
          ) ?? (parts.some((p) => p.startsWith("wasi")) ? "wasi" : "unknown"));
  const current = {
    os: __target ? os : __host.os,
    arch: __target ? parts[0] : __host.arch,
    target: __target,
    profile: __release ? "release" : "debug",
    cross: __target !== undefined,
    zig: __zig,
  };
  const keys = Object.keys(values) as (keyof ConfigValues)[];
  if (!keys.length || keys.some((key) => !Object.hasOwn(current, key)))
    throw Error("invalid configSetting " + label);
  const matches = keys.every((key) => current[key] === values[key]);
  __settings.set(label, { values: { ...values }, matches });
  __settings.set(`//${__package}${label}`, __settings.get(label)!);
  __emit({
    kind: "config_setting",
    name,
    values,
    matches,
    visibility: (visibility ?? __visibility)?.map(__reference),
  });
  return label;
}

function select<const T extends Record<string, unknown>>(
  cases: T & Record<Exclude<keyof T, Label>, never>,
): T[keyof T] {
  const fallback = "//conditions:default";
  const matches: string[] = [];
  for (const key of Object.keys(cases)) {
    if (key === fallback) continue;
    const resolved = __reference(key);
    if (resolved !== key && __settings.has(resolved))
      __settings.set(key, __settings.get(resolved)!);
    if (
      !__settings.has(key) &&
      resolved.startsWith("//") &&
      !resolved.startsWith(`//${__package}:`)
    ) {
      __settings.set(key, JSON.parse(__readSetting(resolved)) as Condition);
    }
    const condition = __settings.get(key);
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
        const a = __settings.get(key)!.values;
        const b = __settings.get(other)!.values;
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
