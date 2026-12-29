---
title: 应用打包
---

`anvix package` 构建选中的打包目标，将每个文件和同名的 `.sha256` 校验文件导出到 `dist/`。用 `--out-dir` 更改目录。重复执行会替换同名产物，保留其他文件。只需缓存路径时用 `anvix build :portable`。普通的无参数 `anvix build` 跳过打包目标。

## 裁剪二进制符号

在链接完成后、签名或打包之前调用 `strip`。规则通过 `-o` 写入独立的缓存产物，保留原文件用于调试。工具、模式和输入都参与缓存计算。

```ts title="BUILD.ts"
import { binary } from "anvix/cc";
import { strip } from "anvix/package";

const exe = binary({ name: "demo", srcs: ["main.c"], flags: ["-g"] });
strip({
  name: "portable",
  input: exe,
  out: "demo",
  provider: "gnu",
  mode: "debug",
  package: true,
});
```

```text title="BUILD.tyl"
import "anvix/cc";
import "anvix/core";
import "anvix/package";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let exe = cc::binary(name: "demo", sources: ["main.c"], options: .{ flags: ["-g"] });
    let portable = package::strip(name: "portable", binary: exe.artifact, out: "demo", options: .{
        provider: .Gnu, mode: .Debug, package: true,
    });
    [exe.rule, portable.rule]
}
```

运行 `anvix package :portable` 导出 `dist/demo` 和校验文件。如果要继续生成压缩包，省略 `package: true`，将返回的产物传给归档规则。

显式选择 `gnu`（`strip`）或 `llvm`（`llvm-strip`）。交叉编译时可以用 `tool` 指定支持目标格式的工具，例如 `aarch64-linux-gnu-strip` 或 `llvm-strip-19`。macOS 系统自带的 Apple strip 参数不同，请指定已安装的 LLVM 工具。

| TS / Tyle 模式 | 效果 |
| --- | --- |
| `debug` / `.Debug` | 移除调试信息 |
| `unneeded` / `.Unneeded` | 同时移除重定位不需要的符号 |
| `all` / `.All` | 按工具对目标格式的 `--strip-all` 策略裁剪 |

裁剪可能影响崩溃堆栈的可读性，建议保留原始文件用于符号化。GUI 组件的按需选择仍需在编译阶段完成。

## Docker 镜像

安装 Docker 和 Buildx，在 `BUILD.ts` 旁的 `image/` 目录放入 Dockerfile 和构建上下文。第一个目标将镜像加载到本地 Docker，第二个目标等构建成功后执行 `docker image save`。两者都不会推送镜像。

```ts title="BUILD.ts"
import { docker } from "anvix/docker";

const image = docker.build({
  name: "image",
  context: "image",
  tag: "demo:local",
  buildArgs: { VERSION: "1.0" },
});
docker.save({ name: "image-tar", image, out: "demo.tar" });
```

```sh
anvix build :image
anvix package :image-tar --out-dir release --checksums sha256,blake3
docker load -i release/demo.tar
```

每次调用都会运行 Buildx，由 BuildKit 检查上下文并复用镜像层。并发构建共享同一 Docker 服务时请使用不同标签。`context` 默认为 `.`，它和显式指定的 `dockerfile` 路径都相对于当前包。省略 `dockerfile` 时，Docker 读取上下文中的 `Dockerfile`。用 `.dockerignore` 排除密钥、`.anvix/`、`.git/` 和导出目录。不要通过 `buildArgs` 传递凭据。

用 `target` 选择构建阶段，`platform` 指定 Docker 平台（如 `linux/arm64`），`builder` 选择 Buildx 构建器。还可以设置 `labels`、`pull` 和 `noCache`。若要跳过本地加载并直接导出，需要选择支持该导出格式的构建器。部分默认 Docker 驱动不支持直接导出 tar。

```ts
docker.archive({
  name: "oci",
  context: "image",
  tag: "demo:local",
  builder: "my-builder",
  format: "oci", // "oci" | "docker"
  out: "demo.oci.tar",
});
```

也可以用 TypeScript 生成 Dockerfile，再将产物传给 `docker.build`。下面的 `server` 是已有的 Anvix 产物，输出文件名为 `server`。命名上下文会将它的**整个父目录**提供给构建器，包括同目录下的其他文件。

```ts
const recipe = docker.file({
  name: "recipe",
  content: `FROM scratch
COPY --from=app /server /server
ENTRYPOINT ["/server"]
`,
});
docker.build({
  name: "server-image",
  context: "image",
  dockerfile: recipe,
  contexts: { app: { directoryOf: server } },
  tag: "server:local",
});
```

## 发布校验文件

默认只导出 SHA-256。用 `--checksums sha256,blake3` 同时导出 `.sha256` 和 `.blake3`，或用 `--checksums blake3` 只导出 BLAKE3。内置包和标记为 `package: true` 的自定义规则都支持此选项。切换算法只影响导出，命中构建缓存时也会生成所选的校验文件。

```sh
anvix package --checksums sha256,blake3 --out-dir release :portable
cd release
sha256sum -c ./*.sha256
b3sum -c ./*.blake3
```

同一次导出中的包和校验文件不能重名。发布时建议使用空目录，避免带上上次导出的其他文件。

## 导出自定义安装包

已有 Python 脚本调用 dpkg-deb、NSIS 或 hdiutil 时，在 `genRule` 中加上 `package: true` 即可。下面的脚本接收输入文件和目标平台，把最终安装包写到 `{out}`。打包工具仍由脚本选择。

```ts title="packaging/BUILD.ts"
import { genRule } from "anvix/core";
import { target } from "anvix/platform";

const ext = target.os === "windows" ? "exe" : target.os === "macos" ? "dmg" : "deb";

genRule({
  name: "installer",
  package: true,
  tool: "python3",
  srcs: ["installer.py", "payload.zip"],
  args: ["{src:0}", "--input", "{src:1}", "--target", target.triple, "--out", "{out}"],
  out: `demo-${target.triple}.${ext}`,
});
```

```sh
anvix package //packaging:installer
anvix package --out-dir release //packaging:installer
anvix package
```

Anvix 原样导出 `out` 指定的单个文件，并为它生成同名的 `.sha256`。例如 Linux x64 目标会得到 `demo-x86_64-unknown-linux-gnu.deb` 和 `demo-x86_64-unknown-linux-gnu.deb.sha256`。多个规则或平台共用导出目录时，所有产物和校验文件的文件名都要唯一。

要让无标签的 `anvix package` 从仓库根目录选中这个子包，在 `WORKSPACE.ts` 的 `workspace({ ... })` 中加入 `members: ["packaging"]`。无参数的 `anvix build` 会跳过打包目标，仍可用 `anvix build //packaging:installer` 单独构建。省略 `package` 或设为 `false` 时，普通规则的行为不变，文件扩展名不影响目标选择。

## 在 Linux 上生成 Windows NSIS 安装包

在宿主机安装 NSIS，并确保 PATH 中有 `makensis`。把 CI 编译好的 Windows 程序放在 `ci/demo.exe`，准备图标和安装脚本。以下两个构建文件任选一个。打包过程不会运行目标程序。

```rust title="BUILD.tyl"
import "anvix/core";
import "anvix/package";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let setup = package::nsis(name: "setup", out: "Demo Setup.exe", script: "installer.nsi", layout: .{ files: [
        .{path: "Demo App.exe", source: "ci/demo.exe"},
        .{path: "assets/icon.ico", source: "assets/icon.ico"},
    ] }, defines: [.{key: "TITLE", value: "Demo App"}]);
    [setup.rule]
}
```

```ts title="BUILD.ts"
import { nsis } from "anvix/package";

nsis({
  name: "setup",
  out: "Demo Setup.exe",
  script: "installer.nsi",
  files: { "Demo App.exe": "ci/demo.exe", "assets/icon.ico": "assets/icon.ico" },
  defines: { TITLE: "Demo App" },
});
```

```text title="installer.nsi"
Unicode true
Name "${TITLE}"
OutFile "${ANVIX_OUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Demo"
Icon "${ANVIX_ROOT}\assets\icon.ico"
Section
  SetOutPath "$INSTDIR"
  File "${ANVIX_ROOT}\Demo App.exe"
SectionEnd
```

```sh
anvix package :setup --target x86_64-pc-windows-msvc --checksums sha256,blake3
```

Anvix 在临时目录运行 `makensis`。`${ANVIX_ROOT}` 指向按 `files` 和 `tree` 布局准备的目录，`${ANVIX_OUT}` 是脚本必须写入的文件，`${ANVIX_ARCH}` 是目标架构。自定义宏通过 `defines` 传入，名字不能以 `ANVIX_` 开头。脚本、ICO、项目的 .nsh 文件都要声明为输入，项目头文件可通过 `!include "${ANVIX_ROOT}\common.nsh"` 引入。只使用可信脚本，NSIS 预处理器可以在宿主机执行命令。

已有 `app` 运行目录时，把它交给 `tree` 并设置 `treePrefix: "app"`（Tyle 使用 `tree_prefix`）。脚本可通过 `File /r "${ANVIX_ROOT}\app\*"` 一次加入 EXE 和 DLL。ZIP 和安装包可以复用同一目录。Windows 目标的 ZIP、MSI 和 NSIS 会检查大小写冲突、保留设备名、非法字符以及结尾的点和空格。

## 一个应用，多个平台

假设项目已有 `main.go`、`go.mod` 和 `README.md`。在 `BUILD.ts` 中声明文件在包内的位置。其他语言的二进制 Artifact 也能直接传入。跨平台编译仍需对应的[目标工具链](/cross/)。

```ts
import { go } from "anvix/go";
import { archive, deb, dmg, macApp, msi } from "anvix/package";
import { host, target } from "anvix/platform";

const binary = go.binary({ name: "demo", srcs: ["main.go", "go.mod"] });
const version = "1.2.3";
const windows = target.os === "windows";
const files = { [windows ? "demo.exe" : "demo"]: binary, "README.md": "README.md" };

archive({ name: "portable", files, prefix: "demo" });

if (target.os === "linux") {
  deb({
    name: "installer",
    package: "demo",
    version,
    maintainer: "Example <dev@example.org>",
    description: "Demo application",
    files: { "usr/bin/demo": binary, "usr/share/doc/demo/README.md": "README.md" },
  });
} else if (windows) {
  msi({
    name: "installer",
    product: "Demo",
    manufacturer: "Example",
    upgradeCode: "ba17be3c-b118-4041-8c7f-64001ac9e12d",
    version,
    files,
  });
} else if (target.os === "macos") {
  const app = {
    product: "Demo",
    identifier: "org.example.demo",
    version,
    executable: "demo",
    files: { "MacOS/demo": binary, "Resources/README.md": "README.md" },
  };
  macApp({ ...app, name: "bundle" });
  if (host.os === "macos") dmg({ ...app, name: "installer" });
}
```

```sh
anvix package :portable --target x86_64-unknown-linux-gnu,aarch64-apple-darwin,x86_64-pc-windows-gnu
anvix package :bundle --target aarch64-apple-darwin
anvix package :installer --target x86_64-pc-windows-gnu
anvix package --out-dir .anvix/dist
```

省略标签时导出当前配置的全部打包目标。多个三元组按顺序构建，全部成功后再导出。默认文件名为目标名加平台和扩展名。自定义 `out` 时使用 `target.triple` 区分平台，同批同名文件会报错。

## 格式和宿主工具

- `archive` 默认在 Windows 目标上生成 ZIP，其他平台生成 tar.gz。两种格式都由 CLI 直接写入。指定 `format: "tar.xz"` 时需要宿主机上的 `xz`。可用 `prefix` 添加顶层目录。
- `deb` 调用 `dpkg-deb`。文件路径相对安装根目录，`depends` 接受 Debian 运行时依赖列表。不要自行写入 `DEBIAN/`。
- `msi` 调用 `wixl`，支持 x86 和 x64，按机器安装到 Program Files。每个产品使用自己的 UUID 作为 `upgradeCode`，同一产品升级时保持不变。使用三段数字版本号。
- `macApp` 将 `.app` 放进 ZIP。`dmg` 在 Mac 上调用 `hdiutil`，生成带有 Applications 快捷方式的压缩磁盘映像。两者按 `Contents/` 下的相对路径放置文件，生成 `Info.plist`，要求 `MacOS/` 下的入口文件可执行。签名见下文，公证需另行处理。

## 共享准备好的目录

将本地文件或生成的产物映射到 `files`。同一文件可映射到多个位置。安装路径必须相对，拒绝符号链接和越界路径。还需要核对许可证或生成额外资源时，先用 `genRule` 准备目录，主输出设为目录中的标记文件，例如 `stage/.ready`。以下两个包共用准备结果，自动排除标记文件。

```ts
archive({ name: "portable", tree: stage, prefix: "player", format: "tar.xz" });
deb({ ...metadata, name: "installer", tree: stage, treePrefix: "opt/player" });
```

## 声明随包动态库

假设 `player` 是可执行目标，`codecSdk` 的标记文件旁有 `lib/`。将 `app()` 的结果传给一个或多个包的 `tree`。

```ts
import { app, archive } from "anvix/package";

const runtime = app({
  name: "runtime",
  binary: player,
  executable: "player",
  linux: {
    maxGlibc: "2.35",
    libraries: {
      bundle: {
        codec: { sdk: codecSdk, patterns: ["libcodec.so.*"], required: true },
      },
      system: ["libc.so.*", "libm.so.*", "libgcc_s.so.*"],
      exclude: ["libvulkan.so.*"],
    },
  },
});
archive({ name: "portable", tree: runtime });
```

Anvix 读取导入表，按文件名匹配 glob，递归复制 `bundle` 中命中的库。每组可指定相对标记文件的 `directory`，同级用 `"."`。默认 Unix 为 `lib`，Windows 为 `bin`。`required: true` 要求每条模式都命中。系统提供的库标成 `system`，禁止随包分发的库标成 `exclude`。两者都不会复制或继续遍历。匹配多个分类或 SDK 会报错。默认拒绝未分类的库，初次接入时可用 `strict: false` 列出并跳过它们。

- `linux` 使用 `patchelf` 将 `bin/` 下程序的搜索路径设为 `$ORIGIN/../lib`，库的搜索路径设为 `$ORIGIN`。
- `macos` 支持单架构和 64 位 Universal Mach-O，使用 `install_name_tool` 从 `MacOS/` 引用 `Frameworks/` 下的动态库。可在对应平台传入 `patchelf` 或 `installNameTool` 目标，默认从 PATH 查找。
- `windows` 忽略 DLL 名称大小写，放在 EXE 旁。

`anvix inspect :player --libs --json` 构建同包内唯一关联的 app，输出包中 `libraries.json` 的内容，包括来源和引用方。多个策略时直接指定 `:runtime`。没有策略时只显示直接导入。通过 [SDK 的 runtime.plugins](/prebuilt/) 声明动态加载的插件并递归解析依赖。直接放入 `files` 的文件只做复制。发布前仍需在目标系统做运行测试。

### 校验 Linux glibc 基线

`linux.maxGlibc` 检查 `app()` 收集的程序和每个随包动态库的 ELF 版本强依赖，忽略弱依赖。超出上限时会报告文件、所需版本和配置上限。可直接复用 [Zig 工具链](/cross/) 的 `linux.glibc`，也可以独立设置上限。校验不会改变编译器。

检查范围不包括系统库和后续单独添加的插件等文件。C++ ABI 和发行版软件包依赖仍需单独确认。发布前请在最低支持的系统上测试。

## 签名

导入 `sign` 并显式选择签名工具。密钥由宿主机的 GPG 密钥环、macOS 钥匙串或 Windows 证书存储管理。构建脚本只填写公开标识，配置和时间戳 URL 中均不要放密码或令牌。宿主机的 PATH 需要包含对应工具。

生成 GPG 独立签名时，替换示例指纹后执行 `anvix package :portable :signature`，同时导出压缩包和签名文件。二进制签名使用 `.sig`，开启 `armor: true` 时使用 `.asc`。

```ts
import { archive } from "anvix/package";
import { gpg, sign } from "anvix/signing";

const input = archive({ name: "portable", format: "zip", out: "demo.zip", files: { demo: "demo" } });
sign({
  name: "signature",
  input,
  out: "demo.zip.asc",
  signer: gpg({ fingerprint: "0123456789ABCDEF0123456789ABCDEF01234567", armor: true }),
});
```

在 macOS 上，先准备应用目录并签名。执行 `anvix package :portable :installer`，两个包复用同一份已签名应用。嵌套的可执行代码需在放入应用前单独签名。可选的 `entitlements` 字段接受 plist 源文件或构建产物。

```ts
import { archive, dmg, macBundle } from "anvix/package";
import { codesign, sign } from "anvix/signing";

const bundle = macBundle({
  name: "bundle",
  product: "Demo",
  version: "1.2.3",
  identifier: "org.example.demo",
  executable: "demo",
  files: { "MacOS/demo": "demo" },
});
const signed = sign({
  name: "signed",
  input: bundle,
  signer: codesign({
    identity: "Developer ID Application: Example (TEAMID)",
    hardenedRuntime: true,
    timestamp: true,
  }),
});
archive({ name: "portable", format: "zip", tree: signed });
dmg({ name: "installer", bundle: signed });
```

在 Windows 上，把 EXE 或 MSI 交给 `sign`。将示例中的指纹替换为证书的 SHA-1 标识。SignTool 使用 SHA-256 计算文件摘要和可选的 RFC 3161 时间戳摘要（`timestampUrl`）。

```ts
import { sign, signtool } from "anvix/signing";

sign({
  name: "signed",
  input: "demo.exe",
  out: "demo-signed.exe",
  signer: signtool({ thumbprint: "0123456789ABCDEF0123456789ABCDEF01234567" }),
});
```

每次构建签名目标时都会重新签名并在导出前验签。原地签名工具只操作副本。签名步骤跳过共享缓存，本地产物保存在 `.anvix/signed`，可用 `anvix clean` 清理。后续打包规则沿用普通缓存配置。

## macOS 后台服务

通过 `anvix/launchd` 生成独立 plist。`daemon()` 用于系统后台服务，`agent()` 用于登录用户。示例假设存在可执行文件 `demo`，并且目标机已配置 `demo` 用户。程序路径指向目标机上的安装位置。

```ts
import { agent, daemon } from "anvix/launchd";
import { archive } from "anvix/package";

const worker = daemon({
  name: "worker",
  label: "org.example.worker",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["worker", "--port", "9000"],
  keepAlive: true,
  package: true,
});

const login = agent({
  name: "login",
  label: "org.example.login",
  executable: "/usr/local/bin/demo",
  args: ["login"],
  runAtLoad: true,
});

archive({
  name: "mac-services",
  files: {
    "usr/local/bin/demo": "demo",
    [`Library/${worker.directory}/${worker.plist}`]: worker,
    [`Library/${login.directory}/${login.plist}`]: login,
  },
});
```

```sh
anvix package :worker :mac-services
plutil -lint dist/org.example.worker.plist
```

`package: true` 允许单独导出 plist。归档里的两个 plist 仍需在部署时安装和注册。生成 plist 不会调用 launchctl。Linux 服务见 [systemd 服务](/systemd/)。

## Windows 原生服务与 MSI

对于已实现 Windows 服务控制管理器（SCM）接口的程序，`native()` 返回供 `msi({ services: [...] })` 使用的配置。每个服务的 `executable` 必须对应不同的 `files` 安装路径。需要支持服务表的 `wixl`。

```ts
import { native, service } from "anvix/windows";
import { msi } from "anvix/package";

const monitor = service({
  name: "DemoMonitor",
  displayName: "Demo Monitor",
  provider: native(),
  executable: "bin/monitor.exe",
  account: "LocalService",
  start: "automatic",
  startOnInstall: true,
});

msi({
  name: "setup",
  product: "Demo",
  version: "1.0.0",
  manufacturer: "Example",
  upgradeCode: "ba17be3c-b118-4041-8c7f-64001ac9e12d",
  files: { "bin/monitor.exe": "monitor.exe" },
  services: [monitor],
});
```

```sh
anvix package --target x86_64-pc-windows-gnu :setup
```

`start` 控制开机启动策略。`startOnInstall` 默认关闭，显式开启后安装时启动。安装和卸载时会停止已有服务，卸载时移除注册。账户可选 `LocalService`、`NetworkService` 或 `LocalSystem`。为自己的产品生成独立的 upgradeCode 并在升级时保留它。

## 用 WinSW 包装普通 Windows 程序

`winsw()` 生成 XML。项目自行提供 WinSW 和应用程序，Anvix 将它们放入同一个 ZIP。这里的 `%BASE%` 表示包装器所在目录。

```ts
import { service, winsw } from "anvix/windows";
import { archive } from "anvix/package";

const config = service({
  name: "DemoRunner",
  provider: winsw(),
  executable: "%BASE%\\demo.exe",
  args: ["serve", "--port", "9000"],
  account: "LocalService",
  start: "automatic",
  restartOnFailure: true,
  package: true,
});

archive({
  name: "windows-service",
  format: "zip",
  files: {
    [config.wrapper]: "WinSW.exe",
    [config.xml]: config,
    "demo.exe": "demo.exe",
  },
});
```

`anvix package :DemoRunner` 只导出 XML 和校验文件。`anvix package :windows-service` 导出 ZIP。部署时解压后可运行 `DemoRunner.exe install` 和 `DemoRunner.exe start`。构建不会执行这些命令。

## 差分发布

```sh
anvix package :portable --delta-from previous/demo --delta-algorithm bsdiff --checksums sha256,blake3
anvix delta previous/app current/app --algorithm zstd --output update.avdelta
```

第一条命令要求恰好一个打包输出。假设文件名为 `demo`，它会同时导出完整文件、`demo.bsdiff.avdelta` 和两者的校验文件。两个差分选项必须一起使用。补丁在导出时生成，命中构建缓存也可以更换基线。客户端需要保留上一个包的原始字节。压缩过的安装包可能只能节省很少的流量。

第二条命令直接比较两个文件或两个目录，输出路径必须尚不存在。目录模式按 BLAKE3 复用未变和改名文件，只对同路径变动文件计算差分。两个命令都必须显式选择 `bsdiff` 或 `zstd`。前者通常更小，后者生成更快。如果单文件差分比完整压缩更大，就存入完整压缩帧。

客户端依赖仓库中的 `crates/anvix-delta`，使用默认功能。先根据可信签名清单验证补丁，再在应用私有目录内还原。

```rust
anvix_delta::apply("previous/app", "update.avdelta", "staged/app")?;
```

目标父目录必须存在，目标路径必须是新路径。客户端校验基线、补丁和还原内容。下载、验签、切换版本及失败时回退到完整包由应用负责。每个文件最多 256 MiB，每棵目录树最多 10 万个文件、8 GiB。目录模式仅支持具有可移植 UTF-8 路径的普通文件，忽略空目录，拒绝符号链接。含符号链接的应用可以比较打包后的文件。

## 签名更新清单

为每个平台单独运行一次打包。将 Ed25519 私钥作为文件保存在可信发布环境中，设置 `ANVIX_UPDATE_KEY_FILE` 指向未加密的 PKCS#8 PEM 文件。私钥放在仓库和输出目录外，仅在可信发布任务中挂载。应用内置对应的 SPKI PEM 公钥。不要在构建脚本或命令行参数里写入私钥内容。

```sh
anvix package :portable --update-app plicowarden --update-platform windows-x86_64 \
  --update-version 0.1.6 --delta-from previous/plicowarden.zip \
  --delta-from-version 0.1.5 --delta-algorithm bsdiff
```

三个 `--update-*` 选项一起启用签名，要求恰好一个完整包。首次发布时省略三个 `--delta-*` 选项。平台 ID 由发布者显式指定，独立于交叉编译参数。打包会额外生成 `update-windows-x86_64.json` 和 `update-windows-x86_64.json.sig`。后者是对原始 JSON 字节的 64 字节 Ed25519 签名。上传时保持字节不变。默认的校验文件照常导出，不论 `--checksums` 如何设置，清单总会包含 SHA-256。

客户端可使用 `crates/anvix-update` 的默认功能。将 JSON 和签名交给 `anvix_update::verify`，使用内置公钥、本地应用 ID、平台和版本下限验签。仅当旧包版本和 SHA-256 都匹配且补丁更小时，`select` 才选择差分包。在任何镜像下载后调用 `Artifact::verify` 校验大小及摘要。应用补丁后，使用 `release.full.verify` 再校验还原文件。验签失败时拒绝清单。差分失败时，可根据同一份可信清单下载并验证完整包。单密钥清单不提供过期检查、阈值签名或密钥轮换。
