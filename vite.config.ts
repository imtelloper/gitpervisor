import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
// 오픈소스 고지 대상(번들에 실제로 들어간 npm 패키지)을 적는다 — scripts/third-party-notices.mjs
import { gpvBundledPackages } from "./scripts/vite-bundled-packages.mjs";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// Monaco 의 codicon.ttf 는 그림이 CC BY 4.0 이라 싣지 않는다 — 그 CSS 의 url 을 Tabler Icons(MIT)로 만든 글꼴로 돌린다
// (scripts/make-editor-icons.py). Monaco 판이 올라 url 이 바뀌면 조용히 원래 글꼴이 실리므로 산출물에서 한 번 더 본다.
function gpvEditorIcons(): Plugin {
  return {
    name: "gpv-editor-icons",
    config: () => ({ resolve: { alias: { "./codicon.ttf": "/src/assets/fonts/editor-icons.ttf" } } }),
    generateBundle(_options, bundle) {
      for (const file of Object.keys(bundle)) {
        if (/codicon[^/]*\.ttf$/.test(file)) this.error(`${file}: Monaco 의 원래 아이콘 글꼴이 번들에 들어갔다 — gpvEditorIcons 의 alias 를 확인하라`);
      }
    },
  };
}

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react(), tailwindcss(), gpvBundledPackages(), gpvEditorIcons()],

  // pdfjs-dist는 첫 PDF를 열 때 처음 만나는 bare import라 사전번들 재최적화→full reload를 부른다.
  optimizeDeps: {
    exclude: ["pdfjs-dist"],
  },

  // 화면 코덱 Worker(screen-codec-client.ts)는 `{ type: "module" }`로 연다 — Vite 기본값(iife) 대신 dev와 같은 ES 모듈로 낸다.
  worker: {
    format: "es",
    plugins: () => [gpvBundledPackages()],
  },

  build: {
    chunkSizeWarningLimit: 1500,
    rollupOptions: {
      output: {
        // 함수형 매칭 — node_modules 경로로 잡아 react-dom/client 같은 서브경로 진입점과
        // scheduler까지 한 청크로 모은다(객체형은 'react-dom' 메인 진입점만 잡아 렌더러
        // ~140kB를 엔트리에 남겼다). 매칭 안 되는 모듈은 undefined → 기본 청킹 유지라
        // Monaco·react-markdown 등 동적 import 전용 의존성을 정적 청크로 끌어오지 않는다.
        manualChunks(id) {
          if (!id.includes("node_modules")) return undefined;
          if (/[\\/]node_modules[\\/](react|react-dom|scheduler)[\\/]/.test(id))
            return "react";
          if (id.includes("@tanstack")) return "query";
          if (id.includes("@xterm")) return "xterm";
          return undefined;
        },
      },
    },
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 39090,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
