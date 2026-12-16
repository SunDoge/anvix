import { build } from "anvix/legacy";
import { filters, device } from "./rules/video.ts";

build({
  bin: "player",
  cpp: [{ src: "native/frame.cpp", flags: ["-O2"] }],
  assets: {
    SCRIPT: {
      tool: "tsrs",
      inputs: ["overlay.ts"],
      output: "overlay.js",
      args: [
        "--ignoreConfig",
        "--strict",
        "--target",
        "ES2022",
        "--lib",
        "ES2022",
        "--outDir",
        "{dir}",
        "overlay.ts",
      ],
    },
    FRAMES: {
      tool: "ffmpeg",
      inputs: ["clip.mkv"],
      output: "preview.gray",
      args: [
        "-v",
        "error",
        ...device,
        "-i",
        "clip.mkv",
        "-vf",
        filters,
        "-frames:v",
        "3",
        "-f",
        "rawvideo",
        "{out}",
      ],
    },
  },
});
