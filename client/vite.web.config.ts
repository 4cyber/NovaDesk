import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Bundles the browser client (WebApp.tsx: the app's own viewer) into two files
// with fixed names, static/novadesk-web.js and .css. They are committed so the
// Rust server can embed them with include_str! even without running npm.
export default defineConfig({
  plugins: [react()],
  // Only the bundle: public/ assets belong to the app, not to static/
  publicDir: false,
  // Library builds leave this to the user; React needs it for its production build
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  build: {
    lib: {
      entry: "src/web.tsx",
      name: "NovaDeskWeb",
      formats: ["iife"],
      fileName: () => "novadesk-web.js",
      cssFileName: "novadesk-web",
    },
    outDir: "../static",
    emptyOutDir: false,
    minify: true,
  },
});
