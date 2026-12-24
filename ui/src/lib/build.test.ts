import { readFileSync } from "node:fs"
import { createRequire } from "node:module"
import { afterEach, expect, test, vi } from "vitest"

afterEach(() => {
  vi.unstubAllEnvs()
  vi.resetModules()
})

test("the build stamp comes from PLANGRAPH_BUILD_SHA first", async () => {
  vi.stubEnv("PLANGRAPH_BUILD_SHA", "0123456789")
  const { default: config } = await import("../../vite.config")
  expect(config.define?.__BUILD__).toBe(JSON.stringify("0123456789"))
})

// The build takes React's own `c` where the graph library asks for `react-compiler-runtime`. That
// was judged for 1.0.0 of the package; another version has to be judged anew.
test("React's own runtime still stands in for the one the graph library asks for", async () => {
  // Written out: the CI selector reads which files the UI reaches for from these very strings.
  const json = (file: URL) => JSON.parse(readFileSync(file, "utf8"))
  const graph = json(new URL("../../node_modules/@xyflow/react/package.json", import.meta.url))
  const lock = json(new URL("../../package-lock.json", import.meta.url))
  expect(graph.dependencies["react-compiler-runtime"]).toBe("^1.0.0")
  expect(lock.packages["node_modules/react-compiler-runtime"].version).toBe("1.0.0")
  const { default: config } = await import("../../vite.config")
  expect(config.resolve?.alias).toMatchObject({ "react-compiler-runtime": "react/compiler-runtime" })
  expect(typeof createRequire(import.meta.url)("react/compiler-runtime").c).toBe("function")
})

// The folder is served at whatever path the web server gives it.
test("the built page asks for its files by relative address", async () => {
  const { default: config } = await import("../../vite.config")
  expect(config.base).toBe("./")
})
