import { build } from "anvix/legacy";
build({
  bin: "score",
  cpp: [{ src: "native/score.cpp", flags: ["-O3", "-std=c++17"] }],
  assets: {
    CLIENT: {
      tool: "dotnet",
      inputs: ["client/Client.csproj", "client/Program.cs"],
      args: [
        "build",
        "client/Client.csproj",
        "-c",
        "Release",
        "--nologo",
        "--no-incremental",
        "-o",
        "{dir}",
      ],
      output: "Client.dll",
    },
  },
});
