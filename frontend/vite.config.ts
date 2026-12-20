import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

export default defineConfig({
  envDir: false,
  build: {
    target: ["es2022", "safari16.4"],
    lib: {
      entry: fileURLToPath(new URL("./src/i18n/boot.ts", import.meta.url)),
      name: "RondclaveLocaleBoot",
      formats: ["iife"],
    },
    license: false,
    modulePreload: false,
    sourcemap: false,
    write: false,
  },
});
