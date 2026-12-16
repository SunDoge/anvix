import { alias, fileGroup, type Label } from "anvix/core";
import { configSetting, select } from "anvix/config";
import { binary, test } from "anvix/cc";

const debug = configSetting({ name: "debug", values: { profile: "debug" } });
const sources = fileGroup({ name: "sources", srcs: ["hello.cpp"] });
const deps: Label[] = ["//lib:greeting"];
const hello = binary({
  name: "hello",
  srcs: [sources],
  flags: select({ [debug]: ["-Wall"], "//conditions:default": [] }),
  deps,
});
alias({ name: "demo", actual: hello });
test({ name: "greeting_test", srcs: ["test.cpp"], deps });
