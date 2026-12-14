import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";

export default defineConfig({
  integrations: [
    starlight({
      title: "Anvix",
      logo: { src: "./src/assets/mark.svg" },
      favicon: "/favicon.svg",
      defaultLocale: "root",
      locales: { root: { label: "简体中文", lang: "zh-CN" } },
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/SunDoge/anvix" }],
      customCss: ["./src/styles/site.css"],
      sidebar: [
        { label: "快速开始", items: ["start", "cli", "editor"] },
        {
          label: "编写构建脚本",
          items: ["targets", "typescript", "external", "toolchains", "cross"],
        },
        { label: "项目指南", items: ["cpp", "cargo", "uv", "workspace"] },
        { label: "构建性能", items: ["cache", "jobs", "trace"] },
        { label: "参与开发", items: ["contributing", "distribution"] },
      ],
    }),
  ],
});
