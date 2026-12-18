/** HTTP shapes. The Rust client and terminal both use dux-protocol. */
export type MessageId = string
export type TaskId = number
export type TopicId = number
export type RunId = number
export type Topic = Readonly<{
  id: TopicId
  title: string
  brief: string
  sources: readonly MessageId[]
}>
export type Task = Readonly<{
  id: TaskId
  revision: number
  origin: MessageId
  goal: string
  topics: readonly TopicId[]
  notify: "auto" | "always" | "on_failure" | "never"
  coordinator: RunId | null
  workers: readonly RunId[]
  remaining_turns: number
  summary: string | null
  workflow: string | null
  steps: readonly { id: string; state: string; run_id: RunId | null }[]
  events?: readonly TaskEvent[]
  state: "active" | "waiting" | "blocked" | "completed" | "failed" | "cancelled"
}>
export interface SendMessage {
  request_id: string
  model: string
  text: string
  skills?: string[]
  reply_to?: MessageId
  /** Optional, capability advertised by an installed plugin. */
  delivery?: {
    plugin: string
    mode: string
    target_run_id: RunId
    expected_attempt_id: string
  }
  /** Optional, per draft. A hint from the client, never proof of authority. */
  attention?: {
    message_id?: MessageId
    seen_through: number
  }
}
export interface TaskControl {
  request_id: string
  expected_revision: number
}
export interface TaskSteer extends TaskControl { text: string }
export interface ChatPart {
  id: MessageId
  group_id: string
  run_id: RunId
  role: "user" | "assistant"
  reply_to: MessageId | null
  text: string
  topic_ids: TopicId[]
  task_ids: TaskId[]
}
export interface TaskEvent {
  id: string
  seq: number
  space_id: number
  task_id: TaskId
  type: string
  source: "user" | "coordinator" | "worker" | "plugin" | "server"
  run_id: RunId | null
  attempt_id: string | null
  data: unknown
}
export interface HistoryPage {
  events: readonly TaskEvent[]
  next_after: number | null
}
