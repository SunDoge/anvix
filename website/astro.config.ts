import { defineConfig } from "astro/config";
import tailwindcss from "@tailwindcss/vite";
import starlight from "@astrojs/starlight";

export default defineConfig({
  vite: { plugins: [tailwindcss()] },
  integrations: [
    starlight({
      title: "Anvix",
      components: {
        Header: "./src/components/Header.astro",
        ContentPanel: "./src/components/ContentPanel.astro",
        MarkdownContent: "./src/components/MarkdownContent.astro",
        Sidebar: "./src/components/Sidebar.astro",
        Hero: "./src/components/Hero.astro",
      },
      favicon: "/favicon.svg",
      defaultLocale: "root",
      locales: { root: { label: "简体中文", lang: "zh-CN" }, en: { label: "English", lang: "en" } },
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/SunDoge/anvix" }],
      customCss: ["./src/styles/site.css"],
      sidebar: [
        {
          label: "快速开始",
          translations: { en: "Getting started" },
          items: ["start", "cli", "editor"],
        },
        {
          label: "编写构建脚本",
          translations: { en: "Writing build scripts" },
          items: [
            "targets",
            "typescript",
            "tyle",
            "external",
            "toolchains",
            "cross",
            "packaging",
            "systemd",
          ],
        },
        {
          label: "项目指南",
          translations: { en: "Project guides" },
          items: ["cpp", "cargo", "prebuilt", "uv", "workspace"],
        },
        {
          label: "构建性能",
          translations: { en: "Build performance" },
          items: ["cache", "jobs", "trace"],
        },
        {
          label: "参与开发",
          translations: { en: "Contributing" },
          items: ["contributing", "distribution"],
        },
      ],
    }),
  ],
});
