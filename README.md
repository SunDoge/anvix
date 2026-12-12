# Anvix · 用 build.ts 扩展 Cargo

一个 Linux 本地构建原型。Cargo 继续负责 Rust crate 和依赖，build.ts 声明 C++ 编译、资源生成和嵌入。两个示例都没有手写 build.rs。

## 先跑起来

使用 Linux x86_64 glibc、较新稳定版 Rust（本次为 1.100.1）、gcc/g++ 和 npm。首次启动需要网络下载锁定的 Rust 包和 tsrs。脚本只在安装 tsrs 时需要 npm。也可以直接将 TSRS 指向本机原生 tsrs 可执行文件。解压后若权限丢失，运行 chmod +x anvix。

```sh
./anvix plan examples/player
./anvix run examples/player       # 需要 ffmpeg
./anvix run examples/player       # 查看 HIT
./anvix run examples/score        # 需要 .NET 8 SDK，dotnet 在 PATH 上
```

启动脚本负责准备 CLI。直接执行 target/release/anvix 可跳过启动脚本内的 Cargo 更新检查。plan 会加载和执行可信的声明脚本，输出 JSON，不调用项目的 C++ 编译器或生成工具。build 生成二进制。run 还会在项目目录内启动程序，目录之后的参数会传给程序。

## 两个可改的例子

* examples/player 是无窗口的播放器处理链。FFmpeg 从随附的合成 FFV1 视频生成三帧 32×32 灰度数据。Rust 用 include_bytes! 嵌入，C++ 计算亮度，运行时 QuickJS 用 overlay.js 生成字幕文本。修改 overlay.js 后重跑，FFmpeg 和 C++ 应命中缓存。将 rules/video.ts 中 placebo 改为 true 即可使用 libplacebo，需 FFmpeg 支持此滤镜且 Vulkan ICD 可用。本机用 Mesa Lavapipe 软件 Vulkan 验证。没有 GUI、音频、实时播放或 Lua。
* examples/score 是一次请求的本地 TCP 自测。Rust 监听随机回环端口，启动真实 C# 客户端，调用 C++ 计算三个特征与权重的点积。编辑 native/weights.h，把第一个 1 改成 2，得分应该从 14 变成 15。这里只验证跨语言构建和调用，没有 CUDA、模型框架或性能压测。客户端 DLL 在缓存目录内，服务端不能脱离该目录单独发布。

## 接入自己的单二进制 Cargo 项目

```sh
cargo new hello
./anvix init hello
./anvix run hello
```

init 从 cargo metadata 读取 bin 名，创建 build.ts、anvix.d.ts、tsconfig.json，已有同名文件时拒绝覆盖。把 .anvix/ 加到项目的 .gitignore。已有 tsconfig 的项目需手动合并。示例声明如下。

```ts
build({
  bin: "hello",
  cpp: [{ src: "native/lib.cpp", flags: ["-O2"] }],
  assets: {
    DATA: { file: "data.json" },
    GENERATED: {
      tool: "python3", inputs: ["generate.py", "data.json"],
      args: ["generate.py", "data.json", "{out}"], output: "generated.txt"
    }
  }
});
```

工具在项目目录中执行。{out} 为指定文件绝对路径，{dir} 为动作私有输出目录。声明所有生成输入。Rust 可以用 include_str!(env!("GENERATED")) 读入文本。C++ 用 extern "C" 导出符号，Rust 端自行声明 ABI。CLI 通过 cargo rustc --bin 和 -C link-arg 传递对象文件。用 Anvix 命令构建，普通 cargo build、cargo test 和 rust-analyzer 尚未接入。

## 重跑测试

```sh
./anvix plan examples/player
python3 tests/smoke.py                  # 需要 cargo 和 ffmpeg
python3 tests/smoke.py --score --vulkan # 额外需要 .NET 8 和 Vulkan/libplacebo
```

脚本操作临时副本。results.txt 是一次实跑，毫秒数含示例程序运行，依赖已下载，非统计基准。

## 设计边界

* tsrs 严格检查后生成 ESM，QuickJS-NG 执行一次并生成可缓存的 Rust 计划。缓存输入为 build.ts、anvix.d.ts、tsconfig.json、rules/ 全目录及 tsrs 二进制。共享 TS 文件请放在 rules/ 下。只支持确定性声明，不支持动态读取外部文件或隐式 npm 依赖。
* 调度顺序固定为 C++、资源、Cargo。每次跑 g++ -E，把包含头文件的预处理结果计入哈希。缓存命中跳过对象编译。C++ flags 只测试了优化级别和语言标准。Cargo 自己判定 Rust 是否重编。HIT 仍有预处理、文件哈希和 Cargo 检查成本。
* 本地缓存位于项目 .anvix/cache，每次核对产物清单和内容 SHA-256。没有 DICE、跨机缓存、并行调度或自动清理。工具的动态库、驱动、SDK、环境变量等并未全部追踪。更换系统环境后清理项目的 .anvix/cache，或为外部生成工具更改 ANVIX_CACHE_SALT。
* 仅用于信任的工程和脚本。工具可以执行任意命令，没有操作系统沙箱。当前原型不能透明替换第三方 build.rs 或完整模拟 Cargo 的构建脚本协议。
