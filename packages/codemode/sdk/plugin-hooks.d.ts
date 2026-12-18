/// <reference path="./plugin.d.ts" />
/** Versioned overload. The legacy definePlugin(name, operations) remains valid. */
interface DuxHookInputs {
  "message.delivery": {
    readonly text: string
    readonly targetRunId: number
    readonly running: boolean
    readonly mode: "default" | "later"
  }
  "context.rank": {
    readonly text: string
    readonly candidates: readonly { readonly id: number; readonly title: string }[]
  }
  "agent.settled": {
    readonly eventId: string
    readonly taskId: number
    readonly runId: number
    readonly outcome: "completed" | "failed" | "cancelled"
    readonly required: boolean
  }
}
interface DuxHookOutputs {
  "message.delivery": { action: "pass" } | { action: "defer"; until: "run.settled" }
  "context.rank": readonly number[]
  "agent.settled": { action: "record" } | { action: "wake"; target: "owner" }
}
type DuxHookName = keyof DuxHookInputs
type DuxHooks = { [K in DuxHookName]?: (event: DuxHookInputs[K]) => DuxHookOutputs[K] }
interface DuxPluginV1 {
  readonly apiVersion: 1
  readonly name: string
  readonly hooks: DuxHooks
  readonly operations?: Record<string, DuxOperation<unknown, unknown>>
}
declare function definePlugin(definition: DuxPluginV1): DuxPluginV1
