import { execFileSync } from "node:child_process"
import { fileURLToPath } from "node:url"

const ui = fileURLToPath(new URL("../..", import.meta.url))

/** The tests serve `dist/`, so it is built from the sources they belong to. */
export default function build() {
  // The jailed save proof serves the dist that the page job already checked.
  if (process.env.OWNER_WEB_KEPT_BASE && process.env.OWNER_WEB_KEPT_UI) return
  execFileSync(process.execPath, ["node_modules/vite/bin/vite.js", "build", "--logLevel", "error"], { cwd: ui, stdio: "inherit" })
}
