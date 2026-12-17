import { defineConfig } from "vite";
import solid from "@solidjs/vite-plugin";

export default defineConfig({
  plugins: [solid({ refresh: false })],
  build: {
    target: ["es2022", "safari16.4"],
    license: true,
    modulePreload: false,
    sourcemap: false,
    write: false,
  },
});
