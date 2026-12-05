import { defineConfig } from "vitest/config";

export default defineConfig({
  define: { __WALLVIEW_VERSION__: JSON.stringify("test") },
  test: { environment: "happy-dom" },
});
