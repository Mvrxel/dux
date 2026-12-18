/// <reference path="./plugin-hooks.d.ts" />
// Type-level checks for the plugin-only environment.
export {}
// @ts-expect-error Host-only Code Mode globals cannot be called by plugins.
tasks.steer(4, "Change the goal")
// @ts-expect-error The event hook has no authority to approve effects.
const invalid: DuxHookOutputs["agent.settled"] = { action: "approve" }
// @ts-expect-error The ranking hook can only return IDs.
const invalidRank: DuxHookOutputs["context.rank"] = ["login"]
