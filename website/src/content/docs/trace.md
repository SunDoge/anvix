---
title: 构建性能追踪
---

远程缓存的 Zstd 编解码事件位于 `compression` 类别。编码事件的 `bytes` 和 `compressed_bytes` 分别表示原始大小和试压后的大小，包含最终选择原样上传的试压结果。解码事件耗时包含等待网络数据的时间。

每次构建默认在工作区 `.anvix/traces/` 保存一份 Chrome Trace Event JSON。无需提前加参数。在运行构建的项目根目录执行以下命令。

```sh
anvix trace                       # 最近一次记录的耗时、慢任务和缓存统计
anvix trace list                  # 按完成时间倒序列出记录和 ID
anvix trace show <id>             # 查看指定记录
anvix trace diff                  # 对比最近两次记录
anvix trace diff <old> <new>      # 对比两个指定 ID
anvix trace json > build.json     # 导出最近一份记录，也可以在 json 后传 ID
```

用 [Perfetto](https://ui.perfetto.dev/) 的 Open trace file 打开 JSON。每个轨道对应一个 Anvix 工作线程。耗时包含子任务，多个线程可以同时工作。diff 按类别和名称汇总时间，不能把各行相加当作总耗时。原始 JSON 的 `traceEvents` 中 `ts` 和 `dur` 单位为微秒。`anvix` 包含命令、目标、模式、成功状态、总时长和文件摘要统计。

- `phase` 分解工作区锁等待、构建图分析、输入检查和执行。`target` 从依赖就绪后开始计时。`cargo` 区分 metadata、输出锁和编译调用，fresh 表示 Cargo 复用了产物。
- `graph reuse` 表示复用了已检查的构建图。`cargo / metadata reuse`、`cargo / dep-info` 和 `cc / depfile` 分别表示省去了 Cargo 元数据查询、Cargo 构建调用和 C/C++ 预处理。`inputs / batch` 区分整批命中、局部更新和首次扫描。外部命令按整体耗时记录，不拆解 rustc 内部阶段。
- `cache` 记录动作命中、恢复、执行或失败。`verify` 表示常驻进程重新检查上次生成的清单。`snapshot`、`hash` 和 `io` 可用于定位快照、BLAKE3 和复制成本。文件大小为逻辑字节数，写时复制不一定产生等量物理写入。
- build、check、plan、query、compdb、test 和每轮 watch 均单独记录，包括返回错误的构建。test 包含测试执行。run 只统计程序启动前的构建。daemon 记录服务端处理时间，不含客户端启动和排队。计时不含追踪文件写入。被强制终止的进程可能没有记录。
- 最近 100 份记录保存在本地，clean 不删除追踪历史。每次最多记录 100000 个事件，超过时用 `anvix.dropped` 标记省略数量。写入失败只打印警告。追踪不保存完整命令行、环境变量或工具输出，分享前仍应检查目标名与文件名。设置 `ANVIX_TRACE=0` 可以关闭。

## 比较构建性能

在 Linux 上用相同的机器和任务并发数运行两个 CLI。第二个路径可省略，省略时只测当前版本。

```sh
./anvix build :anvix
./anvix run //benchmarks:bench -- "$PWD/target/release/anvix" /path/to/baseline/anvix
```

Anvix 先检查基准脚本的类型，再进入 `benchmarks/` 执行脚本，因此请传入 CLI 的绝对路径。基准用临时工程生成 100、1,000 和 10,000 个目标，测量空缓存首次构建、首次热构建、连续五次无改动构建的中位数、单个叶子变化、删除一个产物后的恢复，以及公共输入改变后的全图重建。工作负载是共享上游的文件复制任务，主要反映调度和缓存成本。

CI 在 PR 中用同一台 runner 编译基准分支和待合并版本，结果写入 Actions 运行摘要。Wall 包含 CLI 启动与通信，Engine 是 trace 记录的服务端耗时。Peak 是 daemon 截至当前场景的峰值常驻内存，Queue 是全体任务累计的调度等待时间，可能超过实际耗时。运行次数、恢复次数、抽查的产物内容或 trace 完整性不符合预期会导致检查失败。耗时变化只报告，避免共享 runner 上的偶发波动阻止合并。

## 比较建图性能

在装有 Bun 和 GNU time（`/usr/bin/time`）的 Linux 主机上，用两个支持相同 Tyle SDK 的 release 版本做对比。

```sh
./anvix run //benchmarks:graph -- /path/to/baseline/anvix /path/to/candidate/anvix
```

两个场景各有 40,000 个目标，分别放在单个包和 250 个包中。基准预热后交替运行两个 CLI，每个版本测量六次 `plan //...`，报告总耗时和峰值常驻内存的中位数。计时包含进程启动和计划输出，不执行构建动作。脚本检查目标数量，并逐字节对比每次输出。计划有差异时会停止测量。

## Tyle 增量类型检查

`anvix trace show` 按文件显示编译耗时、检查和复用的函数体数量，以及语法缓存命中的文件数。用 `anvix trace json` 查看编译事件的 `args.tyle_compile`。这些计数无需开启 VM profiler。直接复用整张构建图时，Anvix 会跳过编译，因此不会产生编译事件。

在 Linux 上用同一版本的 Tyle 构建两个 Release 二进制，再从仓库根目录运行以下命令。脚本分别测试单文件和导入本地模块的场景，每次生成 4 万条规则，只构建 `:r0`。每轮先启动新 daemon，再修改入口注释五次，强制重新分析且保持计划不变。每行 JSON 中的 `i=0` 代表首次分析，时间单位为毫秒，`peak` 是该 daemon 自启动以来的峰值 RSS（MiB），`heapGrowth` 是 VM 堆扩容字节数。

```sh
bun benchmarks/tyle.ts /path/to/baseline/anvix /path/to/candidate/anvix
```

## 测量空构建

在 Linux 上用同一工作目录、环境和并发度反复构建同一目标。Hyperfine 2 每轮注入的变量会触发 Daemon 重启。以下命令只在测量常驻进程时移除这两个变量。把 `//:media` 换成项目中的目标。用 `anvix trace list` 确认记录中的进程号保持一致，检查 `anvix trace show` 中的执行和恢复次数。带自定义构建脚本的 Cargo 项目即使全部命中缓存，仍可能调用 Cargo 验证输入。

```sh
hyperfine --shell=none --warmup 3 --runs 25 \
  'env -u HYPERFINE_ITERATION -u HYPERFINE_RANDOMIZED_ENVIRONMENT_OFFSET anvix build //:media'
```

## 诊断日志

构建计时和诊断日志都使用 Rust 的 `tracing`。性能报告只收集 Anvix 的构建 span，`RUST_LOG=off` 也会保留报告。用 `RUST_LOG` 按模块打开诊断日志。日志写入标准错误，标准输出仍可供脚本读取。日志与构建追踪独立，关闭追踪后也可以排查缓存问题。

```sh
ANVIX_TRACE=0 RUST_LOG=anvix::cache=trace anvix build
RUST_LOG=anvix::scheduler=debug,anvix::daemon=debug anvix build
```
