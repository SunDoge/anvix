---
title: 编辑器与代码补全
---

如果构建能通过，编辑器却把 `library` 或 `jsWorkspace` 标成“找不到名称”，先确认 TypeScript 项目同时包含当前脚本和 Anvix 的规则定义。在仓库根目录运行以下命令。

```sh
anvix tsconfig
```

也可以用 `anvix tsconfig path/to/project` 指定扫描目录。命令只读取文件并生成配置，不执行构建脚本。新增包或升级 CLI 后再运行一次。

## 每个包独立检查

根目录配置会包含 `WORKSPACE.ts`。生成的 `paths` 将 `anvix/*` 指向内置模块的 TypeScript 源文件，可在 `import { rust } from "anvix/rust"` 上跳转到定义。每个含 `BUILD.ts` 的包使用独立的 `tsconfig.json`，包括自己的脚本、`rules/**/*.ts` 和 SDK。这样两个包可以各自声明 `const build`。同时含有 `Cargo.toml` 和小写 `build.ts` 的项目使用对应的 `anvix.d.ts`。

CLI 优先使用与内置版本一致的 SDK。找不到时会在扫描根目录的 `.anvix/editor/` 写入副本。如果仓库忽略了 `.anvix/`，新克隆后请重新运行命令。

在编辑器中打开脚本，输入 `import { library } from "anvix/cc"` 查看补全，或在 `library` 上跳转到定义。如果仍有旧诊断，请重启 TypeScript 语言服务，检查当前文件所属项目。

## 已经有 tsconfig.json

CLI 会更新自己生成且未经修改的配置和原始初始化模板。遇到自定义配置时，它会保留原文件，另写 `tsconfig.anvix.json`。如果两个文件都有自定义内容，命令会报错。

编辑器通常不会自动选择这个备用文件。可以在原配置中用 `extends` 引用它，检查合并后的 `files` 和 `include` 是否覆盖了应用源码及构建脚本。如果应用需要独立的类型环境，可以把构建目标移到单独的包，或在安装了 TypeScript 的环境中单独检查。

```sh
tsc -p tsconfig.anvix.json
```

`anvix check` 始终使用内置的严格类型检查配置。修改编辑器选项不会降低构建时的检查强度。
