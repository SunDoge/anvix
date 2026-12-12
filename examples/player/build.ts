import { filters, device } from "./rules/video.js";

build({
  bin: "player",
  cpp: [{src: "native/frame.cpp", flags: ["-O2"]}],
  assets: {
    SCRIPT: { file: "overlay.js" },
    FRAMES: {
      tool: "ffmpeg", inputs: ["clip.mkv"], output: "preview.gray",
      args: ["-v", "error", ...device, "-i", "clip.mkv", "-vf", filters,
             "-frames:v", "3", "-f", "rawvideo", "{out}"]
    }
  }
});
