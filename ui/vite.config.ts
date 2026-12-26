/// <reference types="vitest/config" />
import { execFileSync } from "node:child_process"
import { fileURLToPath } from "node:url"
import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"

function commit() {
  try {
    return execFileSync("git", ["rev-parse", "HEAD"], { stdio: ["ignore", "pipe", "ignore"] }).toString().trim().slice(0, 10)
  } catch {
    return "unknown"
  }
}

const build = process.env.PLANGRAPH_BUILD_SHA || commit()

export default defineConfig({
  base: "./",
  plugins: [react(), tailwindcss(), {
    name: "plangraph-build-stamp",
    /** Expose the same build revision to anonymous HTTP checks and the rendered shell. */
    transformIndexHtml: () => [{ tag: "meta", attrs: { name: "plangraph-build", content: build } }],
  }],
  define: { __BUILD__: JSON.stringify(build) },
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      // The graph library asks for the React compiler's runtime as a package of its own; React 19
      // has the same function in itself, so the scripts hold it once.
      "react-compiler-runtime": "react/compiler-runtime",
    },
  },
  build: {
    // The layout worker is one large file.
    chunkSizeWarningLimit: 1700,
    // Only scripts load by page: the styles stay one file, in one order.
    cssCodeSplit: false,
  },
  test: { include: ["src/**/*.test.ts"] },
})
