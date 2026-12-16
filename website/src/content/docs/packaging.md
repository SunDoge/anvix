---
title: 应用打包
---

`anvix package` 构建选中的打包目标，将每个文件和同名的 `.sha256` 校验文件导出到 `dist/`。用 `--out-dir` 更改目录。重复执行会替换同名产物，保留其他文件。只需缓存路径时用 `anvix build :portable`。普通的无参数 `anvix build` 跳过打包目标。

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
- `macos` 支持单架构 Mach-O，使用 `install_name_tool` 从 `MacOS/` 引用 `Frameworks/` 下的动态库。可在对应平台传入 `patchelf` 或 `installNameTool` 目标，默认从 PATH 查找。
- `windows` 忽略 DLL 名称大小写，放在 EXE 旁。

`anvix inspect :player --libs --json` 构建同包内唯一关联的 app，输出包中 `libraries.json` 的内容，包括来源和引用方。多个策略时直接指定 `:runtime`。没有策略时只显示直接导入。运行时通过 `dlopen` 等方式加载的插件需用 `files` 显式添加。发布前仍需在目标系统做运行测试。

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
