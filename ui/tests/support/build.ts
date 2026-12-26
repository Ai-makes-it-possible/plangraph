import { execFileSync } from "node:child_process"
import { fileURLToPath } from "node:url"

const ui = fileURLToPath(new URL("../..", import.meta.url))

/** The tests serve `dist/`, so it is built from the sources they belong to. */
export default function build() {
  execFileSync(process.execPath, ["node_modules/vite/bin/vite.js", "build", "--logLevel", "error"], { cwd: ui, stdio: "inherit" })
}
