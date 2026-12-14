// Use the portable path by default. Set this to true with a Vulkan device.
const placebo = false;
export const device = placebo ? ["-init_hw_device", "vulkan=vk:0", "-filter_hw_device", "vk"] : [];
export const filters = placebo
  ? "format=yuv420p,hwupload,libplacebo=w=32:h=32,hwdownload,format=yuv420p,format=gray"
  : "scale=32:32,format=gray";
