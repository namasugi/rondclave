import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import solid from "@solidjs/vite-plugin";

export default defineConfig(({ mode }) => {
  const localeBoot = mode === "locale-boot";
  return {
    envDir: false,
    plugins: localeBoot ? [] : [solid({ refresh: false })],
    build: {
      target: ["es2022", "safari16.4"],
      lib: {
        entry: fileURLToPath(new URL(localeBoot ? "./src/i18n/boot.ts" : "./src/entry.ts", import.meta.url)),
        name: localeBoot ? "RondclaveLocaleBoot" : "RondclaveUi",
        formats: ["iife"],
      },
      license: !localeBoot,
      modulePreload: false,
      sourcemap: false,
      write: false,
    },
  };
});
