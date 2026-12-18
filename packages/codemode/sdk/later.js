/// <reference path="./plugin-hooks.d.ts" />
// Optional policy. A client opts into "later" for one targeted follow-up.
export default definePlugin({
  apiVersion: 1,
  name: "later",
  hooks: {
    "message.delivery"({ running, mode }) {
      if (running && mode === "later") {
        return { action: "defer", until: "run.settled" }
      }
      return { action: "pass" }
    }
  }
})
