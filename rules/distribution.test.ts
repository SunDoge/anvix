import { describe, expect, test } from "anvix/test";
import { analyze } from "anvix/testing";
import { distribution } from "./distribution.ts";

describe("distribution", () => {
  test.each([
    ["x86_64-unknown-linux-gnu", "dist/anvix"],
    ["aarch64-apple-darwin", "dist/anvix"],
    ["x86_64-pc-windows-msvc", "dist/anvix.exe"],
  ])("%s executable", (target, expected) => {
    const graph = analyze({
      target,
      build: () => distribution({ name: "dist", cli: { label: ":anvix" } }),
    });
    expect(graph.outputs).toContain(expected);
  });
});
