import { packageDefaults, genRule } from "anvix/core";
import { library } from "anvix/cc";

packageDefaults({ visibility: ["//visibility:private"] });

const generated = genRule({
  name: "source",
  srcs: ["message.txt"],
  tool: "sed",
  args: ["-n", 's/^/const char* greeting() { return "/; s/$/"; }/; w {out}', "{src:0}"],
  out: "greeting.cpp",
});

library({ name: "greeting", srcs: [generated], visibility: ["//:__pkg__"] });
