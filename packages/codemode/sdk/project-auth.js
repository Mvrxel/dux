/// <reference path="./plugin-hooks.d.ts" />
export default definePlugin({
  apiVersion: 1,
  name: "projectAuth",
  hooks: {
    "context.rank"({ text, candidates }) {
      if (!/\b(sso|oauth)\b/i.test(text)) return []
      return candidates.filter(t => t.title === "Login").map(t => t.id)
    },
    "agent.settled"({ outcome, required }) {
      if (required && outcome === "failed") {
        return { action: "wake", target: "owner" }
      }
      return { action: "record" }
    }
  }
})
