import { defineConfig } from "vite";

// Bundles the encrypted channel for the browser client (static/index.html),
// which has no build step of its own. Output is committed so the Rust server
// can embed it with include_str! even without running npm.
export default defineConfig({
  // Only the bundle: public/ assets belong to the app, not to static/
  publicDir: false,
  build: {
    lib: {
      entry: "src/secure/channel.ts",
      name: "NovaSecure",
      formats: ["iife"],
      fileName: () => "novadesk-secure.js",
    },
    outDir: "../static",
    emptyOutDir: false,
    minify: true,
  },
});
