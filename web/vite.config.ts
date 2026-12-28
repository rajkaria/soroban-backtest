import { defineConfig } from "vite";
import { viteSingleFile } from "vite-plugin-singlefile";

// One HTML file with fonts and script inside, so the `backtest` binary can embed it.
export default defineConfig({
  base: "./",
  plugins: [viteSingleFile()],
  build: { target: "es2022", assetsInlineLimit: 1_000_000 },
});
