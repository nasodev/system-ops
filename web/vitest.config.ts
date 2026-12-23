import { defineConfig, mergeConfig } from "vitest/config";
import viteConfig from "./vite.config.ts";

// 시험은 브라우저 대신 jsdom(가짜 DOM)에서 돕니다. 네트워크는 쓰지 않고 fetch를 모의로 바꿉니다.
export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      environment: "jsdom",
      setupFiles: ["./src/test/setup.ts"],
      restoreMocks: true,
      unstubGlobals: true,
    },
  }),
);
