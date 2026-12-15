const zh = {
  nav: "站点导航",
  start: "开发指南",
  cli: "CLI 参考",
  contribute: "参与开发",
  intro: "用 TypeScript 编写构建规则，沿用 Cargo、uv 和 Bun。",
  graph: "开发者与 AI Agent 共享依赖图，按需构建和测试。",
  illustration: "Anvix 将 Rust、TypeScript、Python 和 C++ 目标连接到同一张构建图",
  getStarted: "快速开始",
  rules: "构建规则",
  copy: "复制安装命令",
  copied: "已复制",
  manual: "请手动复制命令",
  guides: "探索指南",
  projects: "按项目开始",
  typescript: ["TypeScript 构建脚本", "用类型检查发现配置错误，把可复用的构建规则拆成模块。"],
  external: ["外部源码与补丁", "锁定 Git 分支和标签，用本地源码联调，按顺序应用补丁。"],
  cache: ["增量构建与缓存", "复用本地产物，在开发机与 CI 之间共享缓存，排查未命中的原因。"],
  cargo: ["Rust 与 Cargo", "从 Cargo 元数据导入构建目标"],
  cpp: ["C 与 C++", "编译原生库并生成编译数据库"],
  workspace: ["JS 与 TS 工作区", "组织 Bun、npm 和 pnpm 任务"],
  uv: ["Python 与 uv", "管理虚拟环境、测试和 wheel 包"],
} as const;

const en: {
  [K in keyof typeof zh]: (typeof zh)[K] extends string ? string : readonly [string, string];
} = {
  nav: "Main navigation",
  start: "Guides",
  cli: "CLI reference",
  contribute: "Contribute",
  intro: "Write build rules in TypeScript and keep using Cargo, uv and Bun.",
  graph: "Developers and AI agents can use the same graph to build and test only what changed.",
  illustration: "Anvix connects Rust, TypeScript, Python and C++ targets in one build graph",
  getStarted: "Get started",
  rules: "Build rules",
  copy: "Copy install command",
  copied: "Copied",
  manual: "Select and copy the command",
  guides: "Explore the guides",
  projects: "Start by project type",
  typescript: [
    "TypeScript build scripts",
    "Catch configuration errors with type checking and share rules across modules.",
  ],
  external: [
    "External sources and patches",
    "Pin Git revisions, test local changes and apply patches in order.",
  ],
  cache: [
    "Incremental builds and caching",
    "Reuse local artifacts, share a cache with CI and diagnose cache misses.",
  ],
  cargo: ["Rust and Cargo", "Import targets from Cargo metadata."],
  cpp: ["C and C++", "Build native libraries and generate a compilation database."],
  workspace: ["JS and TS workspaces", "Organize Bun, npm and pnpm tasks."],
  uv: ["Python and uv", "Manage environments, tests and wheels."],
};

export function ui(locale: string | undefined) {
  const prefix = locale === "en" ? "/en" : "";
  return { t: locale === "en" ? en : zh, href: (slug: string) => `${prefix}/${slug}/` };
}
