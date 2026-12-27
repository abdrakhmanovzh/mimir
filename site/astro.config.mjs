import { defineConfig } from "astro/config";

export default defineConfig({
  site: "https://mimir.iuvenne.workers.dev",
  build: { inlineStylesheets: "always" },
  vite: { server: { fs: { allow: [".."] } } },
});
