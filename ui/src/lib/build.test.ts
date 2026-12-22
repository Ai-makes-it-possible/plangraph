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
