const generated = genrule({
  name: "source",
  srcs: ["message.txt"],
  tool: "sed",
  args: ["-n", "s/^/const char* greeting() { return \"/; s/$/\"; }/; w {out}", "{src:0}"],
  out: "greeting.cpp",
});

cc_library({ name: "greeting", srcs: [], deps: [generated] });
