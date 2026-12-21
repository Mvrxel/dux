/** Globals in dux.code, never injected into third-party plugins. */
import type { MessageId, Topic, TopicId, Task, TaskId, RunId, TaskEvent } from "./client"
type Target = RunId | "parent"
type Receipt = { id: string }
type Reply = string | readonly [string] | readonly [string, string] | readonly [string, string, string]
declare const brand: unique symbol
type Directive = { readonly [brand]: true }
type Worker = { id: RunId; result(): Promise<string>; steer(text: string): Promise<void> }
type TaskView = Task & { events: readonly TaskEvent[]; remainingTurns: number }
type Wait = { until: "all" | "any" } | { question: string }
type SearchHit = { messageId: MessageId; excerpt: string; topics: TopicId[] }
type Edit = { oldText: string; newText: string; replaceAll?: boolean }
type Written = { path: string; hash: string }
declare global {
  /** Paths are relative to the project root. */
  const fs: {
    /** `offset` and `limit` count lines from 1. Only a complete file has a `hash`. */
    read(path: string, options?: { offset?: number; limit?: number }): Promise<{ path: string; text: string; hash?: string; nextOffset?: number }>
    list(path?: string): Promise<{ name: string; type: "file" | "directory" | "link" }[]>
    glob(pattern: string, options?: { path?: string }): Promise<string[]>
    search(text: string, options?: { regex?: boolean; glob?: string; path?: string }): Promise<{ path: string; line: number; text: string }[]>
    /** Every `oldText` must match the current file exactly once unless `replaceAll` is set. */
    edit(path: string, edits: readonly Edit[]): Promise<Written>
    /** Creates a file and its directories. Pass `expectedHash` to replace an existing file. */
    write(path: string, text: string, options?: { expectedHash?: string }): Promise<Written>
    patch(path: string, text: string, options: { expectedHash: string }): Promise<Written>
  }
  const shell: {
    /** Runs bash in the project. `timeout` is in seconds, 120 by default and 600 at most. */
    exec(command: string, options?: { timeout?: number; cwd?: string; maxBytes?: number }): Promise<{
      stdout: string; stderr: string; code: number | null; signal: number | null; timedOut: boolean; truncated: boolean
    }>
  }
  const workflows: {
    list(): Promise<string[]>
    get(reference: string): Promise<Definition>
    save(definition: Definition): Promise<string>
    run(reference: string, input?: unknown): Promise<TaskView>
  }
  const hooks: {
    on(options:
      | { event: string; outcome?: "passed" | "failed" | "completed" | "cancelled"; workflow: string; scope?: "space" | "task" }
      | { event: string; script: string; scope?: "space" | "task"; allowScript?: string }
    ): Promise<string>
    off(id: string): Promise<void>
  }
  const checks: { watch(check: { connector: string; repository: string; revision: string; build: string }): Promise<TaskId> }
  const space: {
    current(): Promise<{ messageId: string, replyTo: string | null }>
    read(input: { messageId: string, offsetBytes?: number }): Promise<{ messageId: string, text: string, nextOffsetBytes?: number }>
    search(query: string, options?: { topicId?: TopicId; limit?: number }): Promise<SearchHit[]>
  }
  const topics: {
    list(): Promise<Topic[]>
    get(id: TopicId): Promise<Topic>
    remember(input: { id?: TopicId; title: string; brief: string; sources: MessageId[] }): Promise<Topic>
  }
  const chat: {
    /** Responder only. After a coordinator report, `to` picks which of the user's messages it answers. */
    reply(parts: Reply, options?: { to?: MessageId }): Directive
  }
  const projects: { list(): Promise<{ id: number, name: string }[]> }
  const tasks: {
    propose(step:
      | { operation: "agent.spawn", helper: "analyst@1" | "editor@1", task: string, sources: string[] }
      | { operation: "project.read", projectId: number, path: string }
    ): Directive
    create(options: { goal: string; notify?: "auto" | "always" | "on_failure" | "never" }): Promise<Task>
    list(): Promise<Task[]>
    get(id: TaskId): Promise<TaskView>
    current(): Promise<TaskView | null>
    /** Responder only. Passes the user's words on without stopping the current turn. */
    tell(id: TaskId, note: string): Promise<null>
    /** Coordinator only. The responder words it for the user while the work continues. */
    report(parts: Reply): Promise<null>
    wait(options?: Wait): Directive
    block(options: { question: string }): Directive
    complete(options: { summary: string; reply?: Reply }): Directive
    fail(options: { reason: string; reply?: Reply }): Directive
  }
  const agent: {
    spawn(options: { task: string; harness?: "dux" | "codex"; model?: string; input?: unknown; peers?: RunId[] }): Promise<Worker>
    send(to: Target, text: string): Promise<Receipt>
    steer(id: RunId, text: string): Promise<void>
    ask(to: Target, text: string, options?: { timeoutSeconds: number }): Promise<Receipt>
    answer(questionId: string, text: string): Promise<Receipt>
    result(id: RunId): Promise<string>
  }
}
type Step = { id: string; needs?: string[] } & (
  { script: string; agent?: never } |
  { agent: { task: string; harness?: "dux" | "codex" }; script?: never }
)
type Definition = { schemaVersion: 1; name: string; steps: Step[] }
