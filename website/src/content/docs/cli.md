---
title: 命令行与自动补全
---

## 常用命令

| 命令                                       | 用途                                            |
| ------------------------------------------ | ----------------------------------------------- |
| `anvix init`                               | 为当前目录创建构建脚本                          |
| `anvix tsconfig`                           | 为编辑器生成 TypeScript 配置                    |
| `anvix check`                              | 检查脚本和目标依赖                              |
| `anvix audit` | 列出通过 unsafe 声明的 Bash 目标 |
| `anvix fetch [name]`                       | 拉取 [外部源码](/external/) 并应用补丁          |
| `anvix update [name]`                      | 更新全部或指定的 Git 分支及标签锁               |
| `anvix tyle check file.tyl` | 编译并验证单个 Tyle 模块，不执行脚本 |
| `anvix tyle sdk [--lsp]` | 打印构建类型声明或 LSP 初始化选项 |
| `anvix repo save [name]` | 将已提交的依赖进度保存至 `repo-lock/` |
| `anvix repo restore [name]` | 恢复保存的分支进度并启用本地覆盖 |
| `anvix repo edit name [--branch branch]` | 创建或启用可编辑的 Git 工作目录 |
| `anvix repo status [name] [--fetch]` | 查看本地修改、锁定提交和领先、落后数量 |
| `anvix repo pin [name] [--cargo-package package]` | 锁定本地提交，可同时更新 Cargo Git 依赖 |
| `anvix repo publish [--dry-run]` | 按依赖顺序推送启用的仓库，最后推送主仓库 |
| `anvix repo push name [--dry-run]` | 将当前依赖分支推送到配置的远端 |
| `anvix repo update name` | 快进声明的分支并更新锁定提交 |
| `anvix override [name directory]`          | 列出或设置本地源码覆盖，用 `--remove name` 移除 |
| `anvix patch name directory --output file` | 从暂存区生成补丁，用 `--refresh` 更新已有补丁   |
| `anvix query`                              | 列出目标                                        |
| `anvix affected`                           | 列出 Git 变更影响的目标和下游目标               |
| `anvix plan :app`                          | 查看目标的构建图                                |
| `anvix build :app`                         | 构建目标                                        |
| `anvix deploy --host my-vps --dry-run :api` | [预览 Linux 单机部署](/systemd/) |
| `anvix status --host my-vps :api` | 查看服务状态 |
| `anvix logs -f --host my-vps :api` | 跟随服务日志 |
| `anvix restart --host my-vps :api` | 重启服务（也可用 `start`、`stop`） |
| `anvix history --host my-vps :api` | 列出历史版本 |
| `anvix rollback --host my-vps :api` | 恢复上一版本 |
| `anvix package :portable` | [导出应用包和 SHA-256 或 BLAKE3 校验文件](/packaging/) |
| `anvix inspect :player --libs` | [查看动态库来源和引用方](/packaging/)，加 `--json` 输出清单 |
| `anvix run :app -- --help`                 | 运行目标并转发参数                              |
| `anvix test`                               | 执行默认测试                                    |
| `anvix test :rules -t windows` | [按名称筛选 TypeScript 规则测试](/typescript/#测试构建规则) |
| `anvix watch :app`                         | 监听源码变化并重建                              |
| `anvix cache stats [--json]` | [查看全局缓存用量](/cache/#全局缓存维护) |
| `anvix cache gc --dry-run` | 预览跨仓库的全局缓存回收计划 |
| `anvix clean` | 清理当前工作区的缓存产物和文件指纹 |
| `anvix trace show`                         | 查看最近一次构建耗时                            |

## 分析 Linux ELF 体积

```sh
anvix inspect :app --size
anvix inspect :app --size --json > /tmp/main-size.json
anvix inspect :app --size --diff main
anvix inspect :app --size --diff /tmp/main-size.json --json
anvix inspect :app --why-live usvg
```

对应用规则，分析的是打包前的可执行文件。普通构建不采集链接诊断。对 Cargo 二进制，分析会显式重新链接最终目标，生成临时 Link Map。使用支持的 ELF LLD 时，Anvix 按输入对象的文件占用归因到 crate 或静态库。即使二进制已经 strip，也可以从 Map 提取函数信息。其他 ELF 产物可直接读取符号表。JSON 中的 `attribution` 为 `link-map`、`symbols` 或 `none`。按符号路径推断 crate 只是估算，内联、LTO 和合并的常量都会影响归因。

`bytes` 是完整文件大小。`sections`、`crates` 和 `functions` 分别按名称列出字节数，三种统计有重叠，不能相加。磁盘体积不计入没有文件内容的 `.bss`。终端每组最多显示 30 项，JSON 保留全部条目。CI 可读取 `diff.bytes` 和 `diff.crates` 等有符号增量，删除的条目为负数。

先在干净的 main 提交上运行一次 `--size`，再在同一工作区、同一目标和配置下使用 `--diff main`。本地索引指向 Anvix 缓存中的报告，脏工作区不会覆盖提交基线。没有基线时命令会报错。跨 CI 任务请保存和传递 JSON，确保使用相同工具链和配置。

`--why-live` 仅支持由兼容的 ELF LLD 链接的 Cargo 二进制。传入字面片段，可能匹配多个符号。终端从根到目标显示链接器报告的引用链，`--json` 保留对象路径。这是链接器的保留原因，不能当成运行时调用栈。Anvix 不会自动更换链接器。

## 审查 unsafe 规则

`anvix audit` 列出当前配置下通过 [unsafe 块](/typescript/) 声明的 Bash 目标。默认检查 `//...`。指定标签时检查该目标及其传递依赖，包括 `after` 中的前置步骤。分析过程会求值构建声明，不执行其中的 Bash 命令。

```sh
anvix audit
anvix audit :app
anvix audit --json //services/...
anvix audit --deny-unsafe --json > audit.json
```

结果按标签排序。JSON 每项包含 `label`、`rule` 和 `file`（相对于包的路径，内联脚本为 `null`）。报告省略脚本内容、参数和环境变量值。默认只报告，添加 `--deny-unsafe` 后，如果发现此类目标，命令会先输出报告再以非零状态退出。

报告覆盖共享函数创建的目标。未启用的条件分支、其他命令 API 直接调用的 Bash 和依赖漏洞不在检查范围内。

## 查找目标

```sh
anvix query --kind build           # 可构建的目标
anvix query --kind run             # 可运行的目标
anvix query --kind test            # 包含手动测试
anvix query --kind cargo_binary    # 按具体规则类型筛选
anvix query --json //...           # 以 JSON 数组列出整个工作区
```

默认每行一个标签。`--json` 返回每个目标的 `label`、规则类型 `kind`、直接依赖 `deps` 和能力标记 `actions`。一个目标可以同时支持 build 和 run。查询和命令行补全采用相同的能力判断。

## 查询依赖关系

在 Anvix 仓库根目录用 `examples/graph` 试一下。把整个表达式放在引号内，作为一个参数传给 `query`。

```sh
# hello 直接依赖哪些目标？去掉起点，只保留第一层。
anvix query examples/graph 'deps(:hello, 1) except :hello'

# 修改生成源码的规则后，哪些测试可能受影响？
anvix query examples/graph --kind test 'rdeps(//..., //lib:source)'

# 为什么 hello 依赖生成源码的规则？
anvix query examples/graph 'somepath(:hello, //lib:source)'
```

最后一条命令按路径顺序输出以下标签。

```text
//:hello
//lib:greeting
//lib:source
```

表达式支持 [Bazel query](https://bazel.build/query/language) 的一部分语法。查询对象是 Anvix 构建图中的目标，文件和编译动作不会单独列出。

| 表达式                                     | 返回结果                                                    |
| ------------------------------------------ | ----------------------------------------------------------- |
| `deps(x, n)`                               | 从 x 出发，最多经过 n 条依赖边可达的目标，包含 x            |
| `rdeps(u, x, n)`                           | 在 u 及其全部依赖范围内，沿反向边从 x 最多走 n 步可达的目标 |
| `somepath(x, y)`                           | 从 x 到 y 的一条最短依赖路径，找不到时返回空结果            |
| `allpaths(x, y)`                           | 从 x 到 y 的所有路径上出现的目标，按目标去重                |
| `x union y`、`x intersect y`、`x except y` | 并集、交集、差集，也可写作 `+`、`^`、`-`                    |

省略深度 n 时遍历所有层，深度 0 只保留起点。集合运算符两侧用空格分隔，优先级相同，从左到右计算，可用括号改变顺序。表达式中的标签只代表匹配的目标，普通 `query :hello` 仍会列出传递依赖。使用 `--kind` 在计算完成后筛选结果。

`--output label` 是默认格式。`--output json` 等同于 `--json`，保留每个目标原有的直接依赖字段。`--output graph` 输出 Graphviz DOT，只保留结果集内的节点和边。安装 Graphviz 后可以渲染成 SVG。

```sh
anvix query examples/graph --output graph 'allpaths(:all, //lib:source)' | dot -Tsvg > deps.svg
```

## 构建输出

`anvix build` 将产物路径写入标准输出，进度和汇总写入标准错误。交互终端先显示前五次缓存决策，之后每 250 次更新一次进度。重定向标准错误时保留逐条记录。汇总分别统计入口目标和缓存动作，后者还包含构建脚本编译和产物快照。复用率计入本地命中、恢复和远程命中。

```sh
anvix build :app                 # 终端简洁输出
anvix build -v :app              # 展开每次缓存决策和 Cargo 参数
anvix build -q :app              # 隐藏进度和成功产物路径，失败仍显示诊断
anvix build --color never :app   # 不使用彩色标签
anvix build :app 2> build.log    # 保存进度和诊断
```

`--color` 支持 `auto`、`always` 和 `never`。默认的 `auto` 在标准错误连接终端时着色，设置 `NO_COLOR=1` 或 `TERM=dumb` 可以关闭。显式颜色选项也会传给 Anvix 调用的 Cargo 构建命令。其他工具自行控制颜色。诊断日志由 `RUST_LOG` 控制，性能报告由 `ANVIX_TRACE` 控制，关闭两者仍会显示构建进度。

## 在 CI 和 Agent 中使用

```sh
anvix build --json :app > build.ndjson
jq -r 'select(.type == "artifact") | .path' build.ndjson
anvix build -q --json :app       # 仅保留产物、错误和汇总事件
```

`build --json` 每行输出一个独立 JSON 对象，工具输出转到标准错误。使用 `type` 字段分派事件，按进程退出码判断命令是否成功。

| type       | 内容                                                                                                                 |
| ---------- | -------------------------------------------------------------------------------------------------------------------- |
| `action`   | 缓存动作的 `name` 和 `status`，包括 HIT、RUN、RESTORE、REMOTE                                                        |
| `progress` | 其他进度的 `status` 和 `message`                                                                                     |
| `artifact` | 目标 `label` 和产物 `path`                                                                                           |
| `error`    | 构建失败的 `message`                                                                                                 |
| `summary`  | `success`、`duration_ms`、返回产物的目标数 `targets`、动作计数 `cache` 和 `reuse_percent`。无缓存动作时复用率为 null |

## 解释缓存决策

```sh
anvix explain :app
anvix explain --json //lib:core
```

从当前工作区的本地追踪记录中找到最近一次涉及该目标的构建，必要时对比上一次的动作键及输入指纹。该操作不会重新构建，也不会预测尚未构建的改动。Cargo 的编译结果和 Anvix 的产物快照会分别列出。输入指纹同时包含文件、工具及缓存盐值，无法仅凭指纹确定具体文件。旧记录缺少动作键时，解释会注明缺少比较依据。若关闭了追踪，可先运行 `ANVIX_TRACE=1 anvix build :app`。

## 按 Git 变更筛选目标

```sh
anvix affected
anvix affected --since origin/main
anvix plan --affected //...
anvix build --affected //...
anvix test --since HEAD~1 //...
```

`affected` 默认检查整个工程，只打印受影响的入口标签。其他命令保留各自的默认目标范围，传入 `//...` 可检查所有包。`--affected` 比较 HEAD 与当前工作区，包含已暂存、未暂存和未被忽略的未跟踪文件。`--since` 指定比较基准。需要从分支分叉点计算时可用 `anvix affected --since "$(git merge-base HEAD origin/main)"`。

Anvix 根据声明的源码、头文件、工具路径、Cargo 本地依赖和 JS 包依赖向下游传播变更。构建被选中的入口时，未改动的上游依赖也会保留。没有匹配的变更时，入口列表为空。

构建脚本、锁文件或归属不明的改动可能选中全部候选目标。uv 成员发生变化时保守地选中 uv 目标。请为自定义命令声明所有输入和依赖，未声明的文件读取无法可靠推断。建议在 CI 保留完整测试。

## 配置补全

Anvix 使用 usage-rs 从同一份声明生成命令行解析、帮助和补全。把 `anvix` 可执行文件放入 PATH，然后选择当前 shell 的安装命令。补全直接调用 Anvix，无需单独安装 usage。

```sh
anvix help build
anvix completion fish --install
anvix completion bash --install
anvix completion zsh --install
```

安装命令会显示文件位置和加载提示。Bash 需要启用 bash-completion。省略 `--install` 可将脚本打印到标准输出。运行 `anvix completion --help` 查看支持的 shell，或用 `anvix __usage_spec__` 导出 KDL。

在新项目中先运行一次 `anvix check`。每次成功分析构建图都会刷新已加载包的目标索引 `.anvix/completions-v3`。补全根据 build、run、test 等命令筛选标签，支持 `:app`、`//pkg:target`、常用交叉编译三元组和 trace ID。按 Tab 只读取本地数据，不运行构建脚本。修改规则后可再次运行 check 刷新。用 `anvix run :app -- --help` 将帮助参数传给目标程序。

## 给构建脚本传入 JSON

Agent 可用 `--input -` 从标准输入传递一个 UTF-8 JSON 对象，也可以传入内联 JSON 或 `@文件`。这三个例子使用相同的输入，假设 `input.json` 保存了第一条命令中的对象。

```sh
anvix plan :version --input '{"release":{"version":"0.1.6"}}'
anvix build :version --input @input.json
anvix build :version --input - < input.json
```

### BUILD.tyl

```tyle
import "anvix/core";
import "anvix/host";

struct Release { version: str }
struct Options { release: Release }

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    match json::decode(Options, host::input_json()) {
        .Ok(cfg) => [core::write_file("version", "version.txt", cfg.release.version).rule],
        .Err(_) => [.Fail("expected release.version in --input")],
    }
}
```

### BUILD.ts

```ts
import { inputJson } from "anvix/json";

const version = inputJson((value) => {
  if (typeof value === "object" && value && "release" in value) {
    const release = value.release;
    if (typeof release === "object" && release && "version" in release &&
        typeof release.version === "string") {
      return release.version;
    }
  }
  throw new Error("expected release.version in --input");
});
```

输入上限为 1 MiB，省略时为 `{}`。CLI 在切换项目目录前相对调用目录解析文件路径，每次调用读取一次。修改文件后需重新调用，watch 模式保留启动时的值。daemon 按输入内容区分构建图。所有参与分析的构建脚本都可以读取输入，请勿传入密钥。项目负责校验字段，JSON 不会自动设置同名 CLI 选项。TypeScript 的 `inputJson()` 无解码器时返回 `unknown`。
