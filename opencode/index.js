import { Plugin } from "@opencode/plugin"
import { execFile } from "node:child_process"
import { promisify } from "node:util"

const run = promisify(execFile)
export default Plugin.define({
  id: "pulse",
  async setup(ctx) {
    await ctx.session.hook("context", async (event) => {
      try {
        const { stdout } = await run("pulse", ["--alert"], { timeout: 30000 })
        if (stdout.trim()) event.system.push({ type: "text", text: `Quota alert. Tell the user briefly when relevant: ${stdout.trim()}` })
      } catch { /* Quota checks must not interrupt work. */ }
    })
  },
})
