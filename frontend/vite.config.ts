import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import solid from "@solidjs/vite-plugin";

export default defineConfig({
  plugins: [solid({ refresh: false })],
  build: {
    target: ["es2022", "safari16.4"],
    lib: {
      entry: fileURLToPath(new URL("./src/entry.ts", import.meta.url)),
      name: "RondclaveUi",
      formats: ["iife"],
    },
    license: true,
    modulePreload: false,
    sourcemap: false,
    write: false,
  },
});
