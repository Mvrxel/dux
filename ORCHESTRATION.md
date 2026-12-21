# Space orchestration

A Space keeps one public conversation. A project Space also has a directory. A Run is one piece of
execution. A Task holds an objective that needs a coordinator, multiple workers,
or a future result. Topics link decisions to public evidence.
The server owns every transition and can keep working with all terminals closed.

## Responder and coordinator

A model that talks, plans, hands out work and collects results all at once does
each of them worse. In every Space, the agent that talks to you never does the
work, and the agent that does the work never talks to you.

```
You <-> Responder <-> Coordinator <-> Workers
```

- The **responder** is the only agent that writes to you. Your message starts it,
  and so does a report from a coordinator. Both times it has the same prompt and
  sees the conversation, the unfinished tasks and the message that started each
  one. It can read files, skills, messages and task states. It has no edits,
  commands or agents. It hands work over with `tasks.create({goal})` and stays
  free for the next question.
- The server starts a **coordinator** as a separate run. It receives the goal and
  your original message, spawns workers and receives their results. It decides
  what you should hear, but its text never reaches the chat.
- `tasks.tell(id, note)` passes your words to a coordinator without stopping it
  or asking for approval. It reads them before its next model call. If you wrote
  while it was making a decision, the server sets the decision aside and gives it
  one more turn. A blocked or waiting task wakes up.
- A coordinator's `reply`, question, failure or `tasks.report(parts)` is saved as
  a report. The responder words it for you. It can read, but only your own
  message can start or change work. Reports in one Space are announced one at a
  time, in order.
- A coordinator can finish without a `reply`, and then you get no message. A
  question or a failure always reaches you.
- Every answer belongs to one of your messages. An answer to a report joins your
  latest message about that task: the request, or a note passed on with
  `tasks.tell`. The responder can pick an earlier one with
  `chat.reply(text, {to: messageId})`. The server ignores a message that is not
  about the task.

A report is never lost. If the responder fails or the server restarts during the
announcement, the server publishes the report as filed. The same path tells you
when a task stops without a decision or needs more authorized turns. Starting a
coordinator allows it one model turn. In Ask mode, delegating further needs
approval.

Tasks started by a script without a model publish their replies as written.
Stopping an answer that has just handed work over stops that work too.

## Personal turns

Main accepts a turn, records its original message and history boundary,
and enqueues the run in one transaction. Up to 64 personal requests can wait
for capacity. The scheduler reserves two of eight generation slots for
interactive work. It checks for automation after three interactive turns.
Clients can disconnect between any two steps.

Only the responder writes assistant messages in personal Spaces. When it has
to look something up, the prompt asks for one short opening sentence before the
first tool call. The server seals that text as its own message before running
the tool, and the final answer follows as a second message. A turn has at most
one opening. Text before later calls stays private, and a silent call adds no
message. Tool results and everything a coordinator or worker writes stay private.
Unfinished work continues from its [saved steps](#saved-steps).

The agent groups recent exchanges by their original questions. A long
answer contributes its beginning, end and a source ID. The agent reserves
space for user messages first. It places retrieved evidence near the
current question and can request exact UTF-8 chunks with `space.read`.
The original public messages stay in SQLite. This process makes no extra
model request.

In Main and other personal Spaces the folder is optional. A responder reads files
and skills there, and a coordinator also gets edits, shell and scripts. The work
stays in the folder that was chosen when you asked for it. A helper that finds
every slot taken waits up to two minutes. Schedules, workflows, hooks and check
watches need a folder, and a coordinator sets them up.

In **Ask** mode, a Space without a folder also has `projects.list` and
`tasks.propose`. A proposal parks the run and releases
the worker. The server checks the action again when the user allows it and
before execution. Each proposal identifies one file read or one bounded
helper call. A completed result is retained for the answering model.
An interrupted operation with an uncertain outcome is never auto-replayed.

## Saved steps

The server saves each model step before running its code, and each result when
the code returns. A run that stops can go on without repeating finished work.

- **After a server restart** the run continues by itself, up to ten times. After
  that it waits for **Continue**. Scripts without a model, workflow scripts and
  external agents stay interrupted, because running them again could repeat an
  effect. So does work whose steps an older server did not save.
- **A script that was cut off** is not run again. The model gets the list of its
  operations with their states and the results that already arrived. It is told
  to inspect an `uncertain` operation before repeating it. A pending decision is
  dropped, and the operation asks again if the model still wants it.
- **An instruction to running work** waits for the current step, then joins
  before the next model call. If the model finished first, its answer stays and
  the run takes one more turn. A decision such as `tasks.complete` is set aside.
  Eight instructions can wait for one run.
- **Continue** after a stop or failure starts a new attempt from the saved steps.
  So does the answer to a question that a worker was waiting for. A coordinator
  that stopped early hands its steps to the run that takes over the task. One
  that ended its turn leaves results in the task, and the next turn starts there.

The Space context is saved with the steps. When it has changed by the time a run
continues, the new one follows the earlier steps, which stay as they were.

Old results are shortened when the steps exceed 512 KiB, then the oldest steps
are left out. A completed run deletes its steps. A stopped run keeps them for
14 days, and continuing it later starts over.

## Try it locally

The following example needs a Linux Code Mode worker and no model account.

```sh
dux code 'await tasks.create({goal:"Check login"}); return tasks.complete({summary:"Internal check passed", reply:["Login works again.", "Safari passed too."]})'
dux tasks
dux search Safari
dux capabilities
```

In the terminal use **Ctrl+T** to inspect goals, worker IDs and private
summaries. Use **Ctrl+R** in chat to quote the selected message. To address
a specific part use `dux message "Which browser?" --model MODEL --reply-to UUID`.
Use `/focus ID` to inspect a worker, then **Ctrl+R** to change its instructions.
Steering joins the worker's next step. If the worker waits for an approval,
steering withdraws the request and starts a new attempt. Cancelling a Task
stops its workers. Cancelling a single worker leaves the Task available for
recovery.

The server checks each message pointer in the same Space. When composing,
capture `attention.message_id` and `attention.seen_through` from the last
rendered Space snapshot. Preserve them across incoming notifications.
Explicit replies take precedence. Context selection uses local full-text
search, up to 32 recent public messages within 24 KiB, relevant goals, draft
focus and unfinished instructions. The ordinary generation handles intent.
A question can be independent, and an ambiguous correction should prompt
a clarification. Routing quality depends on the selected model.

## Coordinate through Code Mode

The model still sees one tool, `dux.code`. Its server-supplied operations are
discoverable with `api()`. See the [declarations](packages/codemode/sdk/code.d.ts).
The responder starts the Task with `tasks.create({goal:"Fix login"})`. Its
coordinator then runs the following.

```js
const fix = await agent.spawn({ task: "Fix the cookie path" })
await agent.spawn({ task: "Check Safari", peers: [fix.id] })
return tasks.wait()
```

Delegation, a workflow launch or a check watch authorizes up to
three follow-up turns. A question continuation uses the same budget.
Waiting releases the JavaScript process. A worker reply settles after its
descendants finish. The default join waits for all required work. A failure,
an unanswered request to the owner, or a granted hook can wake the owner
earlier. Use `tasks.wait({until:"any"})` for the first useful result. A new
coordinator turn can use `tasks.current()` and `agent.result(id)` for evidence.

```js
return tasks.complete({
  summary: "Cookie path verified in Safari",
  reply: ["Login works again.", "Safari passed too."]
})
```

`tasks.block({question})` asks the user for a required decision.
`tasks.report("…")` shares news while the work continues, unless the update
policy is `never` or `on_failure`.
`tasks.fail({reason,reply})` records a failure. Return a directive from the
outermost call. Plain chat can return `chat.reply(parts)`. One to three parts
share a group ID and each has a separate message ID. The optional update
policy is `auto`, `always`, `on_failure` or `never`. Required decisions and
approvals remain accessible. Private here means outside the public transcript.
Authenticated clients can inspect the Task and Activity.

Use `agent.send(id,text)` for a private note delivered at a model boundary.
A note alone starts no paid work. A worker can address `"parent"` or a linked
peer. `agent.ask(to,text,{timeoutSeconds:300})` returns a question ID.
Use `return tasks.wait({question:id})` to suspend and
`await agent.answer(id,text)` to answer once. Questions expire within an hour.
A worker can wait for an answer when a continuation is authorized. Direct
external process workers accept steering through process replacement.

## Reusable workflows

Save a private script with `dux code 'return input.input ?? null'`, then
`dux calls RUN_ID` and `dux save CALL_UUID echo`. Save this definition as
`checks.json` in the same Space.

```json
{
  "schemaVersion": 1,
  "name": "checks",
  "steps": [
    {"id": "browser", "script": "echo@1"},
    {"id": "api", "script": "echo@1"},
    {"id": "join", "needs": ["browser", "api"], "script": "echo@1"}
  ]
}
```

```sh
dux workflow save checks.json
dux workflow get checks@1
dux workflow run checks@1 --input '{"issue":42}'
dux task 1
dux task 1 history
```

Use the returned ID in place of 1. Each version has 1–32 uniquely named
steps. A step takes a pinned private script or an `agent` object with `task`
and optional `harness` (`dux` or `codex`). Pass `--model MODEL` for dux agent
steps. A direct launch authorizes its declared agent work. The server checks
dependencies and starts independent ready steps within available capacity.
Script input contains `input.input` and `input.needs` keyed by dependency ID.
A failed step skips its dependents. Task snapshots include the definition
reference, step states and run IDs. Script-only launches need no model.
In a coordinator, `await workflows.run("checks@1", input)` starts one plan
inside the current Task. Use `return tasks.wait()` to join it.

## Repeat work

A Space with a folder can start a saved workflow on a schedule or after an event.
Main and other conversations support this too.

```js
await schedules.create({ workflow: "checks@1", cron: "0 2 * * *", timezone: "Europe/Warsaw" })
await hooks.on({ event: "check.finished", outcome: "failed", workflow: "triage@1", scope: "space" })
```

The server stores the cause of a launch with the change that observed it. Each
cause starts one task, even after a restart, a repeated webhook or a second tick.
Launches from one schedule or trigger run one after another. The steps use the
folder that the Space had at the start and the model chosen for the profile.

- The conversation leaves out the request itself and names the routine above its
  result. A result follows `notify`, which
  is `on_failure` unless you choose `always` or `never`. A trigger always reports.
- The workflow receives `input.event`. A `check.finished` trigger with
  `scope: "space"` reacts to every signed result, also when no task waits for it.
- Work started by a trigger starts no other trigger. One trigger starts at most 12
  tasks an hour and keeps up to 16 waiting.
- `outcome` narrows `check.finished` to `passed` or `failed`, and `agent.settled`
  to `completed`, `failed` or `cancelled`.

To show a new kind of automation, add its section to `Engine::automations`. Each
item has a title, one line in plain words and the latest outcome. Interfaces show
unknown sections without changes. Describe each new operation in
[operation.rs](packages/protocol/src/operation.rs). A test fails when one is missing.

## Client API

Use the authenticated profile API under `/v1/spaces/{space}`. The Rust
[client](packages/client/src/tasks.rs) exposes the same transport.

| Request | Result |
| --- | --- |
| `POST /messages` | Run admitted with optional `reply_to`, `attention` and plugin `delivery` |
| `GET /events` | Space snapshots with `sequence`, public `messages`, Tasks and Activity |
| `GET /search?q=…`, `GET /topics`, `GET /topics/{id}` | Space-local excerpts, briefs and source IDs |
| `GET /tasks`, `GET /tasks/{id}` | Recent objectives or a specific Task |
| `GET /tasks/{id}/events` | Live Task snapshots over SSE |
| `GET /tasks/{id}/history?after=0` | Ordered events, up to 64 per page with `next_after` |
| `POST /tasks/{id}/steer`, `/cancel`, `/resume` | Send a UUID `request_id`, `expected_revision` and `text` for steer |
| `GET /workflows`, `GET /workflows/{ref}` | Version references or a definition |
| `POST /workflows` | Send `request_id` and `definition` to get an immutable reference |
| `POST /workflows/{ref}/runs` | Send `request_id`, optional `input`, `notify` and `model` to start a Task |
| `GET /automations` | Workflows, schedules, triggers and reusable parts, described for people |
| `GET /capabilities` | Operations, hook grants and delivery policies |

Repeat a dropped request with the original ID and input. Reusing an ID with
different input or using a stale revision returns 409. Refresh before deciding
what to do next. Space sequences and per-Task event sequences are independent.
A slow subscriber can reconnect to a current snapshot and replay Task history.
A restart recovers pending deliveries and unstarted steps, and continues model
work from its saved steps. Interrupted scripts require explicit intervention.
Inspect uncertain effects before starting a replacement workflow.

## Event subscriptions

For profile-installed extensions see the [plugin guide](packages/codemode/sdk/README.md).
For a saved decision script, register a pinned version with approval.

```js
const id = await hooks.on({ event: "check.finished", script: "route@1", scope: "task" })
return id
```

Task subscriptions expire at termination. Use `scope: "space"` to persist
across Tasks or `hooks.off(id)` to remove one. A decision script runs in
isolation with `input.event`. It can return `{action:"record"}`,
`{action:"ignore"}`, `{action:"send",target:"owner",text:"…"}` or
`{action:"wake",target:"owner"}`. A `run` proposal must name the exact
`script` pinned by `allowScript` at registration. That script runs separately
with the ordinary effect approvals. The server commits each delivery decision
before dispatch and retains the original event if a hook fails.

## Local webhook connector

The connector is off by default. To enable it, place a private
`connectors.json` in the server profile, replace the example secret with
a unique random secret of at least 32 bytes and restart dux.

```json
{
  "port": 9751,
  "connectors": {
    "ci": {"space": 1, "secret": "REPLACE_WITH_RANDOM_SECRET"}
  }
}
```

Register a required check in Code Mode before delivery.

```js
await checks.watch({connector:"ci", repository:"app", revision:"abc123", build:"42"})
return tasks.wait()
```

Send a POST to `http://127.0.0.1:9751/webhooks/ci` with a JSON body containing
exactly `repository`, `revision`, `build` and `status` (`passed` or `failed`).
Use headers `webhook-id`, `webhook-timestamp` (Unix seconds) and
`webhook-signature` (`v1,` followed by standard Base64 of the HMAC-SHA256 of
`id.timestamp.rawBody` using the UTF-8 secret). The separate loopback listener
accepts up to 8 KiB and a five-minute timestamp window. It deduplicates IDs
durably and acknowledges after commit. Only matching registrations are affected.
Expose only this connector through a trusted relay if needed. Keep the control
server private.

An optional `destination` on a connector enables signed status notifications.
Use an administrator-controlled HTTPS URL or an HTTP fixture at 127.0.0.1.
Redirects are disabled. The body contains event ID, event type, Space ID and
Task ID. The receiver should deduplicate by event ID. The server makes up to
five delivery attempts with exponential backoff and records the outcome.
