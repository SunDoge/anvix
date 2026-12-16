import { emitTarget, type Visibility } from "anvix/core";

export function ruleTest(options: {
  name: string;
  srcs: readonly string[];
  manual?: boolean;
  visibility?: readonly Visibility[];
}) {
  return emitTarget("rule_test", options);
}

type Callback = () => unknown;
type Mode = "run" | "skip" | "todo";
type Hook = "beforeAll" | "beforeEach" | "afterEach" | "afterAll";
type Case = { name: string; mode: Mode; run: Callback };
interface Suite {
  name: string;
  children: (Case | Suite)[];
  hooks: Record<Hook, Callback[]>;
}
function suite(name: string): Suite {
  return {
    name,
    children: [],
    hooks: { beforeAll: [], beforeEach: [], afterEach: [], afterAll: [] },
  };
}
const root = suite("");
let current = root;
let started = false;
function register() {
  if (started) throw Error("Register tests and hooks before execution");
}
function hook(key: Hook) {
  return (fn: Callback) => {
    register();
    current.hooks[key].push(fn);
  };
}
export const beforeEach = hook("beforeEach");
export const afterEach = hook("afterEach");
export const beforeAll = hook("beforeAll");
export const afterAll = hook("afterAll");

function display(value: unknown): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (typeof value === "bigint") return String(value) + "n";
  if (value instanceof RegExp || value instanceof Error) return String(value);
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
}
function each(declare: (name: string, fn: Callback) => void) {
  return <const T extends readonly unknown[]>(rows: T) =>
    (
      title: string,
      fn: (...args: T[number] extends readonly unknown[] ? [...T[number]] : [T[number]]) => unknown,
    ) => {
      rows.forEach((row, i) => {
        const args = Array.isArray(row) ? row : [row];
        let index = 0;
        const name = title.replace(/%[%#sdifjop]/g, (key) => {
          if (key === "%%") return "%";
          if (key === "%#") return String(i);
          const value = args[index++];
          return ["%j", "%p", "%o"].includes(key) ? display(value) : String(value);
        });
        declare(name, () => Reflect.apply(fn, undefined, args));
      });
    };
}
function add(mode: Mode) {
  return (name: string, run: Callback) => {
    register();
    current.children.push({ name, mode, run });
  };
}
const run = add("run");
export const test = Object.assign(run, {
  each: each(run),
  skip: add("skip"),
  todo: (name: string, fn: Callback = () => {}) => add("todo")(name, fn),
});
export const it = test;
function group(name: string, fn: Callback) {
  register();
  const parent = current;
  current = suite(name);
  parent.children.push(current);
  try {
    if (fn() instanceof Promise) throw Error("describe must be synchronous");
  } finally {
    current = parent;
  }
}
export const describe = Object.assign(group, { each: each(group) });

function equal(a: unknown, b: unknown, seen = new Map<object, object>()): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Object.prototype.toString.call(a) !== Object.prototype.toString.call(b)) return false;
  if (a instanceof Date && b instanceof Date) return Object.is(a.getTime(), b.getTime());
  if (a instanceof RegExp && b instanceof RegExp) return String(a) === String(b);
  if (a instanceof Error && b instanceof Error) return a.name === b.name && a.message === b.message;
  if (Array.isArray(a) && Array.isArray(b) && a.length !== b.length) return false;
  if (seen.has(a)) return seen.get(a) === b;
  if ([...seen.values()].includes(b)) return false;
  seen.set(a, b);
  try {
    if ((a instanceof Set && b instanceof Set) || (a instanceof Map && b instanceof Map)) {
      const rest = [...b];
      for (const value of a) {
        const index = rest.findIndex((other) => equal(value, other, seen));
        if (index < 0) return false;
        rest.splice(index, 1);
      }
      return !rest.length;
    }
    if (a instanceof ArrayBuffer && b instanceof ArrayBuffer)
      return equal(new Uint8Array(a), new Uint8Array(b), seen);
    if (a instanceof DataView && b instanceof DataView)
      return equal(
        new Uint8Array(a.buffer, a.byteOffset, a.byteLength),
        new Uint8Array(b.buffer, b.byteOffset, b.byteLength),
        seen,
      );
    if (a instanceof Promise || a instanceof WeakMap || a instanceof WeakSet) return false;
    const keys = (o: object) =>
      Reflect.ownKeys(o).filter((k) => Object.prototype.propertyIsEnumerable.call(o, k));
    const left = keys(a);
    return (
      left.length === keys(b).length &&
      left.every(
        (k) =>
          Object.prototype.propertyIsEnumerable.call(b, k) &&
          equal(Reflect.get(a, k), Reflect.get(b, k), seen),
      )
    );
  } finally {
    seen.delete(a);
  }
}

const hits = new Map<string, Set<number>>();
export function recordHit(path: string, id: number) {
  let rows = hits.get(path);
  if (!rows) hits.set(path, (rows = new Set()));
  rows.add(id);
}

let active: string | undefined;
let ordinal = 0;
let stored: Record<string, unknown> = {};
let update = false;
const snapshots: Record<string, unknown> = Object.create(null);
function snapshot(value: unknown, hint: string) {
  if (active === undefined) throw Error("Snapshots require a running test");
  const key = active + (hint ? " : " + hint : "") + " #" + ++ordinal;
  if (Object.hasOwn(snapshots, key)) throw Error("Duplicate snapshot " + key);
  const text = JSON.stringify(value, (_, entry: unknown) => {
    if (
      (typeof entry === "number" && !Number.isFinite(entry)) ||
      ["symbol", "function", "undefined", "bigint"].includes(typeof entry) ||
      entry instanceof Set ||
      entry instanceof Map
    )
      throw Error("Snapshots require JSON data");
    return entry;
  });
  const data: unknown = JSON.parse(text);
  snapshots[key] = data;
  if (!update && (!Object.hasOwn(stored, key) || !equal(data, stored[key])))
    throw Error(
      "Snapshot mismatch: " +
        key +
        "; expected " +
        display(stored[key]) +
        ", received " +
        text +
        ". Use -u to update",
    );
}

export function mock(): ReturnType<typeof createMock<unknown[], unknown>>;
export function mock<A extends unknown[], R>(
  fn: (...args: A) => R,
): ReturnType<typeof createMock<A, R>>;
export function mock<A extends unknown[], R>(fn?: (...args: A) => R) {
  return fn ? createMock(fn) : createMock<unknown[], unknown>(() => undefined);
}
function createMock<A extends unknown[], R>(fn: (...args: A) => R) {
  const calls: A[] = [];
  let implementation = fn;
  const wrapper = function (this: unknown, ...args: A): R {
    calls.push(args);
    return implementation.apply(this, args);
  };
  return Object.assign(wrapper, {
    mock: { calls },
    mockClear() {
      calls.length = 0;
      return this;
    },
    mockImplementation(next: (...args: A) => R) {
      implementation = next;
      return this;
    },
    mockReturnValue(result: R) {
      implementation = () => result;
      return this;
    },
  });
}

export function spyOn<T extends object, K extends keyof T>(
  object: T,
  key: K & (T[K] extends (...args: never[]) => unknown ? K : never),
) {
  const original = object[key];
  if (typeof original !== "function") throw Error("spyOn requires a method");
  type Fn = Extract<T[K], (...args: never[]) => unknown>;
  const wrapper = mock<Parameters<Fn>, ReturnType<Fn>>(
    original as (...args: Parameters<Fn>) => ReturnType<Fn>,
  );
  const previous = Object.getOwnPropertyDescriptor(object, key);
  const spy = Object.assign(wrapper, {
    mockRestore() {
      if (previous) Object.defineProperty(object, key, previous);
      else Reflect.deleteProperty(object, key);
    },
  });
  if (!Reflect.set(object, key, spy)) throw Error("Cannot replace method");
  return spy;
}
function calls(value: unknown): unknown[][] {
  const data = (value as { mock?: { calls?: unknown[][] } })?.mock?.calls;
  if (!data) throw Error("Expected a mock or spy");
  return data;
}

function matchers(value: unknown, negate: boolean) {
  function check(pass: boolean, matcher: string, expected?: unknown) {
    if (pass === negate)
      throw Error(
        `Expected ${display(value)} ${negate ? "not " : ""}${matcher} ${display(expected)}`,
      );
  }
  return {
    toHaveBeenCalled() {
      check(calls(value).length > 0, "toHaveBeenCalled", true);
    },
    toHaveBeenCalledTimes(count: number) {
      check(calls(value).length === count, "toHaveBeenCalledTimes", count);
    },
    toHaveBeenCalledWith(...args: unknown[]) {
      check(
        calls(value).some((actual) => equal(actual, args)),
        "toHaveBeenCalledWith",
        args,
      );
    },
    toBe(expected: unknown) {
      check(Object.is(value, expected), "toBe", expected);
    },
    toEqual(expected: unknown) {
      check(equal(value, expected), "toEqual", expected);
    },
    toBeDefined() {
      check(value !== undefined, "toBeDefined");
    },
    toBeUndefined() {
      check(value === undefined, "toBeUndefined");
    },
    toBeNull() {
      check(value === null, "toBeNull", null);
    },
    toBeTruthy() {
      check(Boolean(value), "toBeTruthy", true);
    },
    toBeFalsy() {
      check(!value, "toBeFalsy", false);
    },
    toHaveLength(length: number) {
      if (value == null || typeof (value as { length: unknown }).length !== "number")
        throw Error("toHaveLength needs a length");
      check((value as { length: number }).length === length, "toHaveLength", length);
    },
    toContain(expected: unknown) {
      if (typeof value === "string" && typeof expected === "string")
        return check(value.includes(expected), "toContain", expected);
      if (Array.isArray(value)) return check(value.includes(expected), "toContain", expected);
      if (value instanceof Set) return check(value.has(expected), "toContain", expected);
      throw Error("toContain expects a string, array or set");
    },
    toThrow(expected?: string | RegExp | Error | ErrorConstructor) {
      if (typeof value !== "function") throw Error("toThrow expects a function");
      try {
        value();
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        const ok =
          expected === undefined ||
          (typeof expected === "string"
            ? message.includes(expected)
            : expected instanceof RegExp
              ? expected.test(message)
              : expected instanceof Error
                ? expected.message === message
                : error instanceof expected);
        check(ok, `toThrow (received ${message})`, expected);
        return;
      }
      check(false, "toThrow", expected);
    },
  };
}
export function expect<T>(value: T) {
  return {
    ...matchers(value, false),
    toMatchSnapshot(hint = "") {
      snapshot(value, hint);
    },
    get not() {
      return matchers(value, true);
    },
  };
}

type Result = { name: string; status: "pass" | "fail" | "skip" | "todo"; error?: string };
// Called by the host only after the selected test module has registered its suites.
export async function runTests(input: string): Promise<string> {
  if (started) throw Error("test runner already started");
  started = true;
  const options = JSON.parse(input) as {
    pattern: string;
    snapshots: Record<string, unknown>;
    update: boolean;
  };
  stored = options.snapshots;
  update = options.update;
  const filter = new RegExp(options.pattern);
  const results: Result[] = [];
  let registered = 0;
  function failure(name: string, error: unknown) {
    results.push({
      name,
      status: "fail",
      error: error instanceof Error ? String(error) + "\n" + (error.stack ?? "") : String(error),
    });
  }
  async function visit(s: Suite, path: string[], parents: Suite[]) {
    const chain = [...parents, s];
    for (const item of s.children) {
      const parts = [...path, item.name];
      if ("children" in item) {
        await visit(item, parts, chain);
        continue;
      }
      registered++;
      const name = parts.join(" > ");
      if (!filter.test(name)) continue;
      if (item.mode !== "run") {
        results.push({ name, status: item.mode });
        continue;
      }
      const start = results.length;
      try {
        for (const scope of chain) {
          if (!opened.has(scope)) {
            opened.add(scope);
            for (const fn of scope.hooks.beforeAll) {
              try {
                await fn();
              } catch (e) {
                broken.set(scope, e);
                break;
              }
            }
          }
          if (broken.has(scope)) throw broken.get(scope);
        }
        for (const scope of chain) for (const fn of scope.hooks.beforeEach) await fn();
        active = name;
        ordinal = 0;
        await item.run();
      } catch (e) {
        failure(name, e);
      } finally {
        active = undefined;
        for (const scope of [...chain].reverse())
          for (const fn of scope.hooks.afterEach) {
            try {
              await fn();
            } catch (e) {
              failure(name + " (afterEach)", e);
            }
          }
      }
      if (results.length === start) results.push({ name, status: "pass" });
    }
    if (opened.has(s))
      for (const fn of s.hooks.afterAll) {
        try {
          await fn();
        } catch (e) {
          failure([...path, "afterAll"].join(" > "), e);
        }
      }
  }
  const opened = new Set<Suite>();
  const broken = new Map<Suite, unknown>();
  await visit(root, [], []);
  if (!registered) throw Error("No tests registered in this file");
  return JSON.stringify({
    results,
    snapshots,
    hits: Object.fromEntries([...hits].map(([file, ids]) => [file, [...ids]])),
  });
}
