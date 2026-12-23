import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// 개발용 프록시 (선택): `npm run dev`로 화면을 띄울 때만 씁니다.
// 1. 다른 터미널에서 `system-ops ui --no-open --port 4321`을 켭니다.
// 2. `SYSTEM_OPS_DEV_PORT=4321 npm run dev`로 화면을 띄웁니다.
// 3. 터미널에 나온 주소의 `#token=…` 부분을 붙여 http://localhost:5173/#token=… 을 엽니다.
// /api 요청은 127.0.0.1:{포트}로 넘어갑니다. 서버의 Host·Origin 검사를 통과하도록 두 머리글을 서버 주소로 바꿉니다.
const devPort = process.env.SYSTEM_OPS_DEV_PORT;
const devTarget = devPort ? `http://127.0.0.1:${devPort}` : undefined;

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: devTarget
    ? {
        proxy: {
          "/api": { target: devTarget, changeOrigin: true, headers: { origin: devTarget } },
        },
      }
    : undefined,
});
