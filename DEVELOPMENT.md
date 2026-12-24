# Developing dux

## Run

On macOS or Linux, install stable Rust and Python 3.11 or newer. From the
checkout, build the launcher and the Rune desktop together.

```sh
./scripts/build-desktop.sh
./target/debug/dux
```

Open another directory with `./target/debug/dux ~/code/my-project`. Once
both binaries are built, `cargo run` also opens the desktop. Rerun the build
script after editing the desktop. To put both executables on your PATH,
install them into the same Cargo bin directory.

```sh
python3 scripts/setup-opentui.py
cargo install --locked --path packages/desktop
cargo install --locked --path packages/cli
```

Run `dux` for the desktop, `dux --tui` for the terminal, or `dux --help` for
commands. Close the window or press **Ctrl+C** in the terminal to disconnect.
The server keeps working.

## Personal conversations

The first time you run `dux`, the window takes you through three steps.

1. **Sign in with ChatGPT.** dux opens your browser and waits. If the browser is on
   another computer, copy the link, sign in there, then paste the address of the
   page that did not open. **Connect a VM** runs dux on
   [another computer](CONNECTION.md) instead.
2. **Pick a folder.** The list holds up to four git repositories from your home folder,
   the ones used last. Choose any other folder, or start without one.
3. **Choose when dux asks you.** The preview shows what each mode does with four
   example actions. See [Folders and approvals](#folders-and-approvals).

dux then opens the project with a few things to ask for. The steps are not shown
again. If your account is signed out later, your conversations stay open and a line
above the message box offers to sign in.

Run `dux` or `dux --tui` to open **Main**. In the terminal, sign in with `/connect`
or run `dux login`. Type a question and press **Enter**. You can ask something else while dux works.
The agent that talks to you stays free, because a separate coordinator does the work.

An answer that arrives after something else was said names the message it answers
in a rounded quote above it. Click the quote to jump to the original message
while it is in the conversation, then **Back to reply** to return. Click **1 more reply**
under your message to see that thread alone: the request, your later corrections and every
answer about the same work. What you write there continues the thread. Click
**All messages** or press **Esc** to return.

### Folders and approvals

A project is a folder with one or more Spaces in it. Click **+** beside **Projects**
and browse to the folder. The list comes from the computer where the dux server
runs, so it also works over SSH. Click a folder to open it, or type part of a
path and press **Enter**. **Add** opens the project with a first Space called
General. Use **+** beside the project to add another Space.

To move an existing Space, click the folder beside its name, or run
`dux folder ~/code/shop --space Shop` with a path on the server. dux then reads
the folder's `AGENTS.md`, edits files and runs commands there. Without a folder,
a Space has no file or shell access. Changing the folder applies to new requests.
Work already in progress, including its helpers, stays in the folder where it began.

Commands use your OS account, so they can reach files outside the folder and use
the network. Choose in **Settings** or with `dux mode` when dux asks you first:

- **Auto** (`auto`) is the default. Edits to visible files in the folder,
  commands that only look at it, such as `ls` or `git status`, and new helpers
  run right away. A model checks every other command and lasting change first.
  dux asks you when that check finds planted instructions, possible harm or
  something hard to undo that you did not ask for.
- **Ask** (`ask`) asks before each edit, command and helper.
- **Full access** (`full`) runs everything without a check.

A new choice also covers work in progress. The check can miss something. It does
not contain a command the way a sandbox would, so choose **Ask** for a folder you
do not trust.

### Follow the work

For anything that edits files, runs commands or takes long, dux starts a task with
its own coordinator and keeps talking to you. The coordinator can start helpers for
separate parts, and decides what is worth telling you.
**Work** shows each task with its helpers, what they are doing and what is
waiting for you. Open a task to see what its coordinator did itself. In a wide window it stays beside the conversation. Open
a helper to read its instructions, progress and result, add a hint, or stop it.
The files it changed with `fs.edit`, `fs.write` or `fs.patch` are folded at the bottom. Changes made by
shell commands are not listed there. A task can use up to 16 helpers. Stopping the task,
or the answer that is just starting it, stops everyone working on it.

### Spaces

Use the left sidebar to search your projects and Spaces. **+** beside **Spaces**
adds one without a folder. Two projects can use the same Space name. On small screens,
open the current Space name first. In the terminal, use `/space Ideas`.
Each personal Space keeps its own history. Opening one never uses the folder
you launched dux in. Only a folder you choose applies.

```sh
dux --personal Ideas
dux ask "Compare the two estimates above" --space Ideas
dux inbox --space Ideas --follow
dux ask "Which one includes shipping?" --space Ideas --reply-to MESSAGE_UUID
```

The first command opens the desktop. The other commands work without a
window. `ask` returns a receipt as soon as the server saves your message.
`inbox` prints the recent public view. Use `--follow` for live changes.
Pass `--request-id UUID` to reuse an identity when retrying from a script.

New profiles default to `gpt-6.3-astra` with `medium` reasoning effort.
Set `DUX_MODEL` before creating a profile to start with a different model.
To change the saved model, choose one available to your account in
**Settings** or use `/model NAME`. Reported token counts include helper
calls when the provider supplies usage.

### Permissions in Main

In **Ask** mode, a Space without a folder can still request a single action.
Run `dux projects --attach ./notes` on a Linux host to link a project. The model
can see linked project names and paths. Reading a file requires a separate decision for that relative
path. An Analyst or Editor can use one model call with up to four selected
messages from this Space. Each helper has no tools. The owner receives
the findings and writes the public reply. Use a project window for schedules
and saved workflows.

Inspect the request and choose **Allow once** or **Reject**. In the
terminal use **F7** or **F8**. Typing “yes” sends an ordinary message.
Pending decisions survive closing the client and restarting the server.
They expire after 30 minutes. Disconnecting a folder invalidates pending
reads, including after you reconnect the same folder.

```sh
dux projects
dux projects --detach PROJECT_ID
dux approvals
dux decision APPROVAL_UUID
dux decision APPROVAL_UUID allow
```

Add `--space NAME` to `projects` or `approvals` for another personal Space.
The decision command also accepts `deny`.

### Using a VM

Keep the server and its private profile on the VM. From a computer with
an authorized SSH key and a verified host key, run `ssh -t my-vm dux --tui`.
Reconnect with the same command after a network interruption. Keep the
loopback server and its token private. This release has no native pairing
between a desktop on one machine and a server on another.

## Desktop

Pass a folder, as in `dux .`, to open a project. Use `dux --space NAME`
to open a named project Space in the current folder. The buttons at the top right open **Work** and **Settings**. On narrow
windows the panel covers the conversation. Close it with **×** or **Esc** to
return to your draft.

- **Settings** lets you choose a folder, approvals, a model and a theme. **System** follows changes
  to your desktop appearance by default. Choose **Light** or **Dark** to
  override it. The choice is saved in your local dux profile.
- **Settings** also shows recent topics when available. Token counts cover the
  displayed runs with reported usage. They do not measure your remaining
  subscription allowance.
- **Work** lists server tasks by goal and standalone runs in the current
  view. Search filters this list. Choose a row to see a task summary or
  a run's history.
- **Work → Files** shows changes against HEAD, Markdown files and task handoffs.
  Switch between Changes and Documents to inspect a patch or read the result.
- **Work → PR** reads the current branch's pull request and checks using
  GitHub CLI on the server. It requires a github.com origin and an authenticated
  `gh`. Refresh results are shared for 15 seconds.
- **Work → Preview** renders HTTP(S) pages with Chrome or Chromium installed
  on your desktop. Enter a URL or `localhost:3000` (on this computer, not the
  connected server). Click links, drag to scroll, or compare **Fit**, **Desktop**
  and **Phone** widths. The preview refreshes every two seconds and uses a
  disposable browser profile. Use **Open in browser** for sign-in or typing.
- A workflow shows one bar per step. Open it to see which steps depend on each
  other, what each one is doing and what it returned.
- **Automations**, beside **Work**, lists saved workflows, schedules, reactions to
  events and what dux can reuse, with how the latest use went. Ask dux in the
  conversation to add, change or remove one. A Space needs a folder first.
- **Needs you** in the sidebar collects decisions and paused work from every Space.
- While the panel is closed, up to two lines above the message box show paused
  and running work.
- Expand **Technical log** in a task to see its recent events. Select a helper
  or a step to open its run.

Project windows start in **Local** mode. Try the sample handoff or type a goal.
Press **Enter** to send and **Shift+Enter** for a new line. Use the arrow on
an unfinished handoff to add instructions.
Review the draft or operation before choosing **Approve** or **Reject**.
Click a collapsed `handoff.md` to read it again.

For model chat, run `dux login` in a shell. Choose a model under the message box
or type `/model`. Choose **Local** to return to offline tasks.
Hover over a recent public message or tab to its reply arrow to quote
that specific message. A quoted reply uses the selected model and leaves
existing work running. To change a worker's instructions, focus the worker
and use its instruction arrow.
While dux answers, the send arrow becomes **Stop** for the newest response
on screen. Type a message to bring the arrow back and keep talking. Use
**Resume** under a stopped response to continue from its last finished step. Replies draw
as Markdown, and a reply that is still arriving shows three dots until its
first words land.

Click **+** or type `/` at the start of a message. Keep typing to filter,
use **↑** and **↓** to select a command, then press **Enter** or **Tab**.
Press **Esc** to dismiss the list. Start a message with `//` to send a literal
leading slash.

| Command | Action |
| --- | --- |
| `/model` | Choose a model. Use `/model NAME` for a known slug or `/model off` for local tasks. |
| `/work` | Open the task list. |
| `/focus ID` | Open a run by number. |
| `/latest` | Return to the latest tasks. |

### Verify the desktop

```sh
./scripts/verify-dux.py --desktop
```

This builds both executables and drives the desktop in a temporary profile
without a display server, API key or model account. Inspect the PNGs, JSON
trees, input scripts and `actions.txt` under the printed evidence directory.
The driver checks the server's actual decisions and export results.

Before editing the UI or the driver, keep the printed evidence directory.
After each change, compare against that directory:

```sh
./scripts/verify-dux.py --desktop --compare "$BASELINE"
```

Open the printed `review.html` locally. Compare the same scene at the same
size, including light and dark restored windows and their narrow versions.
Check text clipping, contrast, focus, draft retention and whether closing a
panel returns to the conversation. Follow Tree and Input links to diagnose
differences. Changed means different PNG bytes, not necessarily a regression.
Review missing scenes before accepting a new baseline. Fix issues and repeat.

To compare existing runs without rebuilding, including partial captures after
a failure, run `python3 scripts/desktop_review.py "$CURRENT" --compare "$BASELINE"`.
Keep both directories in place and private; the page links to local evidence.

To capture an existing space, use the same launcher. The tree includes
element keys, accessible labels and layout bounds. Treat both files as private.

```sh
dux --snap window.png --tree window.json --size 1120x760
```

Use `--script input.json --at 1.0` with the capture flags to replay one
second of input. For example, the following script fills the sample task
without sending it. Scripts can send real messages and approve operations
in the selected profile. Use the isolated driver for unattended testing.

```json
[{"t": 0.1, "type": "tap", "key": "example"}]
```

Run desktop checks locally from the checkout.

```sh
cargo fmt --manifest-path packages/desktop/Cargo.toml --check
cargo clippy --manifest-path packages/desktop/Cargo.toml --target-dir target --locked --all-targets --all-features -- -D warnings
cargo test --manifest-path packages/desktop/Cargo.toml --target-dir target --locked
(cd packages/desktop && cargo deny --locked check advisories bans sources)
```

With Chrome or Chromium installed, exercise the preview against an isolated
loopback page (no internet access needed):

```sh
cargo test --manifest-path packages/desktop/Cargo.toml --target-dir target --locked preview -- --include-ignored
```

## Terminal

Run `dux --tui` to use the [OpenTUI bindings](https://opentui.com/docs/bindings/rust).
Type `/exit` and press **Enter** to quit.

The setup script downloads the matching native library from the
[OpenTUI release](https://github.com/anomalyco/opentui/releases/tag/v0.9.18),
checks its SHA-256 digest and extracts it into `.opentui/`. It caches the
archive for the Git hook. To use your own matching library, set
`OPENTUI_LIB_DIR` to its absolute directory.

The prebuilt library includes LGPL-licensed FFmpeg. Before distributing a
binary, follow [OpenTUI's linking and distribution instructions](https://opentui.com/docs/bindings/rust/install)
and include the notices and relinking information from the native archive.

### Terminal spaces and activity

In project mode, each directory has a persistent `default` space. Run `dux --tui --space qa` in the
directory or `dux ~/code/my-project --tui --space qa` from anywhere. In the terminal
use `/spaces` to list names and `/space NAME` to open or create one. Each
terminal chooses its own space. Switching spaces keeps work running.

A space separates conversations in the same folder. All spaces in the folder
share the files. A profile holds up to 64 spaces per canonical directory.
Names are case-sensitive and use letters, digits, dots, hyphens or underscores
(up to 64 UTF-8 bytes).

Write a goal and press **Enter** to start a run. Add steps after semicolons.

```text
Keep tasks alive; Save work locally
```

The chat follows the latest task in the space and shows earlier tasks above
it. Click an earlier message to open its activity. The task number ties the
goal, follow-ups, draft and decision together across clients and restarts.

| Shortcut | Action |
| --- | --- |
| **Ctrl+T** | Toggle Activity on the right, or below the chat on narrow terminals |
| **Page Up / Down** | Scroll Activity while open, otherwise scroll the chat |
| **Ctrl+P / Ctrl+N** | Focus the previous or next task, including older history |
| **Ctrl+L** | Follow the latest task again |
| **Ctrl+R** | Reply to the selected Space message or steer a focused worker or offline handoff |
| **Esc** | Cancel steering or close Activity |
| **Ctrl+O** | Open or close the focused handoff draft |

The offline workflows add each steering message to the handoff as a step and
regenerate the draft. A new draft needs a fresh approval. Each handoff takes
up to eight follow-ups. When the draft is ready, reply `y` to approve it or
`n` to reject it. The first valid decision wins. Other messages start an
independent task using the `reviewed` workflow unless steering is active.

With a mouse, click the update count or the `handoff.md` card to open them,
**Approve** or **Reject** to answer, and **↑** to send. Click the example on
the welcome screen to fill an empty composer. You can edit it before sending.

A message that could not be sent returns to the composer with the reason.
Sending the same text again starts it once.

### Terminal settings

Press **F2**, click **Settings**, or submit `/settings` in an empty composer.
Use **↑** and **↓** to select a row. Press **Enter** or click to change it.
**Esc** returns to the chat with your text intact.

Open **Theme** or submit `/theme` to browse ten built-in themes and your own.
Type to filter, use **↑** and **↓** to preview, then press **Enter** to save
or **Esc** to restore your previous theme. The checkmark shows the saved
choice. **Ctrl+U** clears the filter.

**Mode** follows the terminal by default and uses dark colors if the
terminal doesn't report a preference. Use **←** and **→** to choose Dark
or Light explicitly. You can also switch the landscape to a pixel logo
and expand the chat to the full terminal width. Small windows hide artwork
and shortcut hints to keep the controls accessible.

dux saves these choices in `$DUX_HOME/terminal.json`. To add a theme,
save a file like `$DUX_HOME/themes/Ocean.json` and restart the terminal UI.

```json
{
  "dark": {
    "background": "#071721",
    "panel": "#102735",
    "element": "#204153",
    "text": "#ebfaff",
    "muted": "#94b6c8",
    "accent": "#66e2d5",
    "secondary": "#3274ba"
  }
}
```

Add a `light` object with the same fields for a second variant. A single
variant applies to both modes. Colors accept `#rgb` or `#rrggbb`. The filename
supplies the name, up to 32 ASCII letters, digits, spaces, hyphens or
underscores. Use up to 64 themes of at most 64 KiB each. Settings shows
a warning for invalid files or a duplicate name. If the saved theme is
missing, dux uses Sunset. It leaves malformed preferences untouched.

## Connect ChatGPT

Press **/** in the empty chat composer to see the account commands. Type a command
and press **Enter**. Press **Esc** to return to the workflow.

| Terminal UI | CLI | Action |
| --- | --- | --- |
| `/connect` | `dux login` | Sign in with ChatGPT and allow dux to use your plan |
| `/status` | `dux status` | Show the saved account and whether you granted plan access |
| `/models` | `dux models` | Fetch the models visible to that account |
| `/logout` | `dux logout` | Revoke the session and remove local tokens |

From the checkout, use `cargo run -- login` and the same pattern for the
other commands. `dux connect` is an alias for `dux login`. To open a directory
with the same name as a command, use a path such as `dux ./login` or
`dux -- login`.

Sign in with an [eligible ChatGPT plan](https://developers.openai.com/siwc/token-sharing-open-source).
Open the link if the browser doesn't launch. Over SSH, press **y** in the
terminal UI to copy the link, or use `dux login --no-browser`. If your
browser can't reach the callback, copy the full URL from its address bar.
Paste it directly into the waiting dux terminal. In the CLI, press **Enter**.
Treat that URL as private. Never paste it into a chat or bug report.

A sign-in link expires after five minutes. Starting another sign-in replaces
the pending one. To cancel, press **Esc** in the terminal UI or type
`cancel` and press **Enter** in the CLI.

The server keeps one ChatGPT registration per dux profile. Use a separate
`DUX_HOME` for another account or workspace. The private file `chatgpt.json`
contains the registration and unencrypted OAuth tokens. Sign-out keeps
the host and registration IDs for the next login. If dux cannot confirm
revocation, disconnect it in [ChatGPT usage settings](https://chatgpt.com/settings/usage).

Status shows the last verified grant and refreshes it near expiry. The model
list comes from OpenAI. These commands do not send prompts or change the
offline workflows.

## Chat with a model

In a project terminal, run `/models` after signing in. Use `/model NAME` with a listed slug to enable
ChatGPT in this terminal. `/model off` returns to the local workflow. Each new
project terminal starts offline. A selected model sends new messages and recent
completed chat turns in the same space to the Responses API using your plan.
Offline handoffs stay local.

The server stores the conversation in SQLite, sends `store: false` and
`stream: true`, and commits text in batches before publishing snapshots.
A batch survives a server crash. A power loss can drop the end of a reply that
was still arriving, because only the next step waits for the disk.
Up to eight responses can run concurrently in a profile. Requests beyond
that in project mode return a busy error. Main queues new messages. A reply is limited to 32 KiB. A failed or interrupted
reply keeps its partial text. Only a completion event marks a reply complete.
The server uses `reqwest` for cancellable asynchronous HTTPS streams and
keeps account access on the existing credential worker.

```rust
let space = client.open_space(&directory, "development")?;
let chat = client.chat(space.id);
let input = Prompt::new(model, "How do I run tests?");
let task = chat.send(&input)?;
```

Retry the same input with its original request ID if the connection drops.
Use `client.live(space.id)` for the latest text or `client.show(task.id)` to
look up a specific task.

### Steer, cancel and resume

Sending a new question starts an independent run. In model chat **Ctrl+R**
quotes a specific message. Asking about progress leaves the original work
running. Use `/focus ID` and **Ctrl+R** on an active worker to steer it directly.
The instruction joins after the current step, so a running command finishes
first. Use `/cancel` to stop at once. If the worker waits for an approval,
steering withdraws the request and starts a new attempt instead. Activity
records instructions, attempt changes and token counts when the provider
supplies them.

See [Space orchestration](ORCHESTRATION.md) for Task controls, event history,
workflow definitions, subscriptions and authenticated connectors.

`/cancel` stops the focused response. Its partial text stays in the space.
`/resume` continues after cancellation, interruption or failure with the same
model, user instructions, selected skills and [saved steps](ORCHESTRATION.md#saved-steps).
Each attempt reads current project instructions. Starting a new attempt may use
more of your plan. A task allows up to 32 attempts, including the first one.

```rust
// Read before the next model call. The attempt stays the same.
let revised = chat.steer(task.id, &Steer::new("Only the server tests"))?;
if let Some(reply) = revised.chat {
    let stop = Control::new(reply.attempt_id);
    let stopped = chat.cancel(task.id, &stop)?;
    let restart = Control::new(reply.attempt_id);
    chat.resume(stopped.id, &restart)?;
}
```

Retry the same control with the same request ID. The server rejects a
new control for a superseded attempt. Closing a terminal leaves the server
running. After a server restart, unfinished replies continue by themselves
from their last finished step.

### Project instructions and skills

Each agent has one role and one prompt. The [responder](packages/agent/src/prompt/responder.md)
talks to you. Private work starts from a short [base](packages/agent/src/prompt/system.md)
followed by the [coordinator](packages/agent/src/prompt/coordinator.md) or
[worker](packages/agent/src/prompt/worker.md) prompt. All of them get the
space directory's `AGENTS.md` when present. Use `/skills` to list
available skills and `/skill NAME` to include one in your next chat task.
`/skill off` clears the selection. The server looks for
`.agents/skills/NAME/SKILL.md` in the project first and then in your home
directory. Use a single-line `description` in the leading front matter for
the picker. The directory name is the skill ID. Sources must be ordinary
files, up to 32 KiB each. Symlinks are skipped.

Project instructions, selected skills, the current message and its context share
a 64 KiB budget. Earlier public messages come on top, up to 128 messages or
128 KiB. When a conversation outgrows that, dux leaves out the oldest exchanges
until 64 messages or 64 KiB remain. A bounded set of topic briefs, matching
excerpts, quoted messages and unfinished instructions can accompany the current
turn. Unselected skills stay out of model input. The server records source
names in Activity and keeps the original instructions on disk. Selecting a
skill supplies text only. It cannot run commands or grant permissions.

### Prompt cache

ChatGPT reads the part of a request it has seen before from a cache, up to the
first difference. Keep the beginning of a request the same from one request to
the next:

1. Rules for every message: the dux prompt and `AGENTS.md`. They are a developer
   message, because newer models never cache top-level `instructions`.
2. Earlier messages, then the current one.
3. Rules for this message only, such as a selected skill.
4. The Space context. In a conversation it is assistant commentary, because the
   cache ends at the newest user message or tool result and the next message
   gets another context.
5. Model steps and tool results. Only add to them. When work continues later and
   its context changed, the new context goes at the end.

The `session-id` header names the conversation. ChatGPT reads every request from
the beginning without it. OpenAI does not document this header. All agents in a
space share one name, derived from the installation and the space.

Activity shows the cached part of each response's input tokens. A low number
after the first few messages means that something near the beginning changes.

## Code Mode

On Linux, dux exposes one model tool named `dux.code`. Its input is a JavaScript
function body with top-level `await` and `return`. Use the same runtime from the
terminal without a model or sign-in.

```sh
dux code 'return api()'
dux code 'return api("fs.patch")'
dux code 'const file = await fs.read(input.path ?? "README.md"); return file.text.length'
```

The last command prints the length of the text and a run number. In the
terminal UI, use **Ctrl+T** to inspect Activity. Open `/calls` to see the source,
operation states, call IDs and returned JSON for the focused run. Use
`/save length` to save the most recent successful top-level call, or
`/save length CALL_ID` for a specific call. This copies the exact source
already stored on the server. It takes no additional model request.

### Private and shared scripts

```sh
dux calls RUN_ID
dux save CALL_ID length
dux run length@1 --input '{"path":"Cargo.toml"}'
dux publish length@1
dux run project:length --space qa
dux scripts
```

Use the run number and call UUID from your session. Each private version lives
in the current Space. Retrying the same save returns the original version.
Publishing creates `.dux/scripts/length.js` in the project and leaves existing
edits intact. Commit the file to share it. A `project:` reference reads the
current file at execution time. Inspect project scripts before running them.

The terminal accepts `/scripts`, `/publish length@1` and
`/run project:length {"path":"Cargo.toml"}`. In a Code Mode call, use
`await scripts.run("length@1", {path:"Cargo.toml"})`. Direct runs, including
scheduled runs, use no model tokens unless the script explicitly starts
model work. A chat request can still use tokens to generate code and respond.

### Schedules and agents

```sh
dux schedule length@1 '0 9 * * 1-5' --timezone Europe/Warsaw --notify on_change
dux schedules
dux runs
dux unschedule SCHEDULE_ID
```

Schedules pin a private version. Add `--workflow` to schedule a saved workflow
such as `checks@1`. Cron uses five fields and defaults to UTC.
The server must be running. Missed ticks coalesce into one run when the server
returns. A schedule cannot overlap itself. The default `on_failure` posts a
failed run to chat. `on_change` shows the first result and subsequent changes.
Use `always` or `never` for unconditional behavior. Approval requests remain
visible. To inspect a quiet run, use `/runs` and `/focus ID`.

```js
const worker = await agent.spawn({ task: "Check login on Safari" })
await worker.steer("Include private browsing")
return await worker.result()
```

A dux child inherits the current model. Supply `model` for a standalone script,
or use `harness: "codex"` for an installed, authenticated CLI in ephemeral
read-only mode. Both can consume credits. The server records the child number
in the parent's Activity. Focus it and press **Ctrl+R** to steer it directly.
A later call in the same parent can use `agent.result(id)` or
`agent.steer(id, text)`. A child continues independently when the client
disconnects. A steered external process restarts with the updated instructions.

### Execution and permissions

dux prewarms one QuickJS process and retires it after a single invocation.
The worker uses a Linux syscall allowlist, a 32 MiB JavaScript heap, a CPU
limit and a three-second timeout between host calls. The host checks each
operation. A single call supports up to 64 operations including nested scripts.
Source is limited to 32 KiB and results to 16 KiB. An attempt that answers
you is bounded to 12 model steps and 16 top-level calls. A coordinator or
a helper with a folder gets 40 steps and 64 calls. Each is told when three
steps remain.

- `fs.read`, `fs.list`, `fs.glob` and `fs.search` work under the project root.
  They use Linux `openat2` and reject links, credentials and the dux profile.
  `fs.read(path, {offset, limit})` returns up to 64 KiB of whole lines from
  a file of up to 1 MiB, and `nextOffset` when there is more. Search takes
  literal text, or a regular expression with `{regex: true}`. Search and glob
  skip hidden entries, build output and dependency directories. Pass `path`
  to start in one of them. Results are bounded to 100 matches. Use `skills.list()` and `skills.load(name)` to
  inspect the configured skill roots.
- The agent that answers you can only read. It hands edits, commands,
  schedules and other agents over to a separate coordinator with
  `tasks.create({goal})`. Scripts, coordinators and workers can request the
  effects below. See [Space orchestration](ORCHESTRATION.md#responder-and-coordinator).
- `fs.edit(path, [{oldText, newText}])` replaces exact text and keeps the
  file's line endings. `fs.write(path, text)` creates a file and its missing
  directories. To replace a whole file, pass `{expectedHash: file.hash}` from
  a complete `fs.read` to `fs.write` or `fs.patch`. An approval
  shows the resulting lines. If the file changes while you decide,
  nothing is written.
- `shell.exec(command, {timeout, cwd})` runs a command in bash with
  the server user's OS permissions. It gets the server's `PATH`, home, user,
  locale, time zone and temporary directory. Other variables, such as provider
  keys, are not passed on. The timeout is 120 seconds unless you set up to 600.
  A timeout stops the command and returns its output with `timedOut`. Long
  output keeps its beginning and end. `maxBytes` raises that limit to 64 KiB
  for each stream. Processes left in the command's group stop when it exits. A shell
  command can access files outside the project and use the network. Inspect
  the exact command and the repository code it invokes before approving.
- Operations requested by JavaScript that change files, run shell commands,
  manage schedules or start or steer agents require a fresh decision in **Ask**
  mode. In **Full access** they run immediately.
- In **Auto**, the default, fixed rules in
  [review.rs](packages/agent/src/review.rs) admit routine effects. For others the
  server asks the run's model, at low effort, about the exact operation. It sends
  your own messages, and separately what the run has read, written and run. A clear
  answer starts the effect. A concern or an unusable answer is checked once more,
  and without a clear answer the run waits for you with the reason. The server
  reads the attempt and the mode again after a check. Each check uses model
  credits and counts towards the reported tokens. Scripts you start yourself run
  without a check. Scripts started by a schedule, hook or workflow are checked.
- Codex helpers run in Codex's own read-only sandbox. dux does not see their
  commands.
- Approvals are single-use. Cancelling or steering a model attempt retires
  its pending decision. A restart starts a new attempt and never repeats an
  uncertain effect. The model is told to inspect the workspace first.
  Direct scripts can be cancelled and run again explicitly with new input.
- The server stores source, inputs and returned data locally. Keep secrets
  out of them. A completed tool call sends its bounded result or error and
  call ID back to the model. Intermediate file contents stay local unless
  returned. A model can choose to return sensitive data from a project.
  Only use chat in directories you trust.

See the [plugin SDK](packages/codemode/sdk/README.md) for a typed read-only
extension, an example and installation instructions.

## Dev tools

Press **F12** to toggle dev tools. Dev tools need at least 42 columns and 18
rows. Use **←** and **→** to switch panels and **Esc** to close. **↑** and
**↓** still scroll the chat.

- **Performance** shows OpenTUI's frame rate, timings and updated cell counts.
- **Activity** in dev tools shows the last nine updates this terminal received, newest
  first, with elapsed time since the view opened. It keeps recording while
  the tools are closed. Use the run history for steps between snapshots.

To add a panel, build an OpenTUI widget and register it alongside Activity
in [`packages/tui/src/dev_tools.rs`](packages/tui/src/dev_tools.rs) with
`Panel::widget("My panel", &body, my_panel(app))`. The widget can subscribe
to a typed message with `app.on_message` and receive updates from a producer
through `app.proxy()`. Keep any history bounded. Use the existing snapshot
stream for run data and keep database access on the server.

## Workspace

The root Cargo workspace builds the `dux` launcher, server and terminal.
The desktop lives in a separate workspace under `packages/desktop` with a
pinned Rune revision, its own lockfile and the same Rust lint levels. This
keeps renderer builds out of the root CI checks. The launcher finds
`dux-desktop` beside its own executable. Both interfaces use `dux-client`
for commands and live events.

| Directory | Package | Responsibility |
| --- | --- | --- |
| [packages/agent](packages/agent) | `dux-agent` | Pure agent decisions and bounded context construction |
| [packages/cli](packages/cli) | `dux` | Commands, server startup and live integration tests |
| [packages/client](packages/client) | `dux-client` | HTTP requests and live subscriptions |
| [packages/codemode](packages/codemode) | `dux-codemode` | Sandboxed JavaScript worker, message format and plugin SDK |
| [packages/desktop](packages/desktop) | `dux-desktop` | Native window and headless rendering |
| [packages/local](packages/local) | `dux-local` | Profile paths, locks and server discovery files |
| [packages/protocol](packages/protocol) | `dux-protocol` | Shared command and snapshot types |
| [packages/server](packages/server) | `dux-server` | HTTP routes, execution, approvals and SQLite |
| [packages/tui](packages/tui) | `dux-tui` | Terminal views and input |
| [packages/workflows](packages/workflows) | `dux-workflows` | Built-in workflow plugins and their proposed actions |

Add a library with `cargo new --lib --name dux-example packages/example`.
Cargo discovers it through `packages/*`. Declare shared versions and local
paths in the root `[workspace.dependencies]` and enable only the dependencies
each package uses with `dependency-name.workspace = true`. Keep one root lockfile.

## Server and SQLite

Opening dux starts one local server per profile. Quitting disconnects the
client and leaves the server running. After a server restart, unfinished
offline workflows resume automatically. Active model work sends its last
request again and continues from its saved steps, up to ten restarts per run.

On Unix, the default profile is `$XDG_STATE_HOME/dux` or `~/.local/state/dux`.
On Windows it is `%LOCALAPPDATA%\dux`. Set `DUX_HOME` to an absolute private
directory to use another profile. On Unix it must be owned by you with mode
`0700`. Keep the profile private. It contains the database, its write-ahead
log and a `server.json` file with a temporary loopback port and bearer token.

The server alone writes `dux.db`. Inspect the current runs and ordered history
with the SQLite shell in read-only mode.

```sql
SELECT id, workflow, state, task FROM runs ORDER BY id;
SELECT step, message FROM history WHERE run_id = 1 ORDER BY step;
SELECT id, directory, name FROM spaces ORDER BY id;
SELECT id, at, actor, kind, message FROM activity WHERE run_id = 1 ORDER BY id;
```

The offline demo workflows are available through the local API. The `solo`
workflow drafts a Markdown handoff for approval. The `reviewed` workflow
first checks for a verification step and adds one if needed.

### Personal conversation protocol

The following authenticated routes use the same `/v1` prefix as project
commands. The live protocol and work cursors stay the same.

| Route | Request and result |
| --- | --- |
| `GET /profile` | Server ID, profile generation, Main ID, features, model and account state. |
| `PUT /profile/model` | Set the model for future personal turns with `{"model":"MODEL"}`. |
| `PUT /profile/approvals` | Choose `{"approvals":"auto"}`, `"ask"` or `"full"`. Read the current value from `GET /profile`. |
| `PUT /spaces/{space}/folder` | Set the folder for new requests with `{"directory":"/path"}`, or `null` to remove it. |
| `GET /repositories` | Up to four git repositories under the home folder, the ones used last first. |
| `GET /spaces/{space}/runs/{id}` | One run and its recent activity, including helpers. |
| `POST /spaces` | Send a UUID `request_id` and `name` to create a personal Space. |
| `POST /spaces/{space}/turns` | Send a UUID `request_id`, UTF-8 `text` up to 16 KiB and optional `reply_to` and `attention`. A committed receipt returns HTTP 202 and the request, message, run and attempt IDs. |
| `GET /spaces/{space}/projects` | List linked projects. |
| `POST /spaces/{space}/projects` | Set `attached` for a `project_id` with a fresh `request_id`. |
| `GET /spaces/{space}/approvals` | List pending personal operations. |
| `GET /approvals/{id}` | Inspect an immutable action, its target, scope, attempt, revision and expiry. |
| `POST /approvals/{id}/decisions` | Send `request_id`, `attempt_id`, `expected_revision` and boolean `allow`. The first current decision wins. |

Repeat a turn with the same text, Space, quote and request ID to retrieve
its original receipt. Changing the draft focus alone leaves the receipt
valid. Changed intent returns 409. Invalid text returns 400, an oversized
message 413, missing account access 409, a known usage limit 429 and a
full queue 503. Errors after admission appear on the saved run.

The client writes unconfirmed messages under `outbox/` in its private
profile. Each file uses AES-256-GCM and a fresh random nonce. The key is
in `outbox.key` in the same profile. Protect the whole directory. Anyone
with both files can recover the message. Reconnection replays pending
messages for the same server and profile generation using their original
IDs. The server owns the committed conversation.

### Space protocol

Local clients send authenticated HTTP requests under `/v1`.

| Route | Request and result |
| --- | --- |
| `POST /spaces` | Send an absolute `directory` and `name`. Returns a stable `id` and `name` and ensures the folder has a default space. |
| `GET /spaces/{space}` | Read the space, names in this directory and the latest eight tasks with their activity. |
| `GET /spaces/{space}/events` | Subscribe to the same snapshot over server-sent events. |
| `GET /spaces/{space}/skills` | List skill names and descriptions. |
| `POST /spaces/{space}/messages` | Send up to eight optional `skills` by name, a UUID `request_id`, model slug `model` and `text`. Returns the saved run with its chat messages and attempt ID. |
| `POST /spaces/{space}/code` | Send a UUID `request_id`, optional JSON `input`, and either `op: "eval"` with `source` or `op: "run"` with `script`. Returns the saved run. |
| `GET /spaces/{space}/code` | List the 64 most recent script and child IDs, including silent runs. |
| `GET /spaces/{space}/runs/{id}/calls` | Inspect the 16 most recent calls, their originating messages, parent calls, source, elapsed time, operations and results. |
| `GET /spaces/{space}/scripts` | List private versions and project references. |
| `POST /spaces/{space}/scripts` | Save a successful call with `from` (call UUID) and `name`. |
| `POST /spaces/{space}/scripts/publish` | Create the project file for a private `script` reference. |
| `GET /spaces/{space}/schedules` | List active schedules and next timestamps in Unix seconds. |
| `POST /spaces/{space}/schedules` | Send `request_id`, `script`, `cron`, and optional `input`, `timezone` and `notify`. |
| `POST /spaces/{space}/schedules/{id}/remove` | Disable future occurrences. |
| `POST /spaces/{space}/runs` | Send `task`, `workflow` and a UUID `request_id`. Returns the run. |
| `POST /spaces/{space}/runs/{id}/steer` | Send `text` and a UUID `request_id` to add an instruction to an unfinished task. Running model work reads it at its next step and keeps its attempt. Returns the updated run. |
| `POST /spaces/{space}/runs/{id}/cancel` | Send a UUID `request_id` and the current `attempt_id` to stop generation. |
| `POST /spaces/{space}/runs/{id}/resume` | Send a new UUID `request_id` and the stopped `attempt_id` to begin a new attempt from the saved steps. |

Both space reads accept `?focus=RUN_ID` to end the page at that task. The
`previous` and `next` fields identify adjacent tasks outside the page. Omit
`focus` to return to the newest tasks. The server stores activity and state
together before publishing. Activity IDs order the events, and `at` is UTC. A page includes the latest 96 events per task.
Clients can skip snapshots and reconnect to the current page. Reuse a request
ID for retries of the same operation. Tasks and follow-ups are single lines
of up to 512 UTF-8 bytes each.

### Live conversation

Run `dux live --space notes` for one public view, or add `--follow` for a
snapshot followed by newline-delimited changes. The CLI expands compact
appends to deltas. The desktop and terminal subscribe to the same conversation with
work updates enabled.

The loopback server requires its usual bearer header on every read and
WebSocket upgrade. Commands still use HTTP and their original request IDs.
The first public message carries the originating chat request ID so a client
can reconcile an update that arrives before the HTTP response.

| Route under `/v1` | Result |
| --- | --- |
| `GET /home?focus=17` | A consistent view of space 17, its cursor, names in the directory, pending approval count and public conversation. |
| `GET /spaces/17/timeline?before=42` | Up to eight complete public messages with positions below 42, in chronological order. |
| `GET /live?focus=17&gzip=true` | Upgrade with subprotocol `dux.live.v1`. The first frame supplies the view. With gzip enabled, a snapshot can arrive as one binary gzip member. Other frames are JSON text. |

Keep the view and cursor together for the same profile and space. Pass
`&epoch=UUID&after=SEQ` to reconnect. The server returns `ready` for a current
cursor, a delta for a recent cursor, or a fresh snapshot when the epoch,
position or replay budget requires it. Replay covers at most 128 journal
entries and 32 KiB of JSON. A snapshot fits in 16 KiB before compression,
with at most eight history items and eight active replies. A positive
`offset` counts omitted UTF-8 bytes. Get a complete saved message using
`before=position+1`. If `older` is true, use the first position for the next page.

Apply a delta only when `prev` matches the local sequence. A single append
uses `{"append":[41,43,9,10,"more"]}` for previous sequence, new sequence,
reply key, UTF-8 byte offset and text. A batched delta carries `prev`, `seq`
and an ordered list of `changes`. Check the key and offset before appending.
A finish confirms the final byte length and position. Save the new cursor
only after applying the entire frame.

Send `{"ack":{"epoch":"UUID","seq":43}}` cumulatively. A connection can have
up to 128 outstanding frames or 64 KiB of unacknowledged payload across
space changes. Send `{"focus":18}` to switch spaces or `"resync"` to recover
from a mismatch, then wait for the requested snapshot. The Rust client
handles these checks in `Client::live`, `Live::select` and `Client::resume_live`.
Use `Live::interrupt_handle` to stop a reader while it waits on an idle socket.
Disconnecting leaves execution on the server.

### Desktop and terminal synchronization

Both interfaces use `Client::workspace` for the first page and
`Workspace::follow` on a reader thread. Adding `&work=true` to the live URL
wraps the first frame and subsequent work changes in
`{"work":{"revision":12,"feed":...}}`. The nested frame uses the normal live
protocol. An unchanged public cursor can carry a new work revision and a
`ready` frame. An ordinary text append stays compact. A client applies it only
to the matching run, attempt, message and UTF-8 byte offset.

On navigation, initial connection or a newer revision, the client reads
`POST /v1/spaces/{space}/work`. This read-only request describes the pinned
run, known activity positions and states, task revision, last public message
position and locally available message IDs and lengths. The gzip response
contains the ordered window of up to eight runs, changed entries with their
latest activity, new public parts for that window and changed task summaries.
The client restores omitted text from the live view or returned parts. A
work read can be ahead of the live cursor, so older appends cannot replace
a longer answer. A missing prefix or changed epoch requires a fresh page.

The work revision and public cursor are independent. Private activity does
not advance the public cursor. The reader rediscovers the local endpoint
and resumes the selected space after a disconnect. Only a user command can
retry an action. The existing space and server-sent event routes remain
available for clients that request full snapshots.

### Run protocol

Existing tasks without a directory and new submissions to `POST /runs` remain
available through the profile API. These tasks have no space. Read `GET /runs/{id}`
or subscribe to `GET /runs/{id}/events` for server-sent events. `GET /events`
follows the latest run and returns `null` while the profile is empty.
Each connection starts with a full snapshot including the ordered history.
A slow client can skip intermediate snapshots. Reconnect for the current one.
Send the pending `approval` UUID and an `allow` boolean to
`POST /runs/{id}/decision`. Only an approved run has a `GET /runs/{id}/handoff`
export. Use `GET /health` to probe the server and `POST /stop` to shut it down.

### ChatGPT account protocol

Use the same local bearer token for all routes under `/v1/chatgpt`.
`POST /login` returns a login ID and browser URL. Poll `GET /login/{id}`
for a pending `null`, an account, or an error. For manual completion, send
the full redirect as `{"url":"…"}` to `POST /login/{id}`. Cancel with
`DELETE /login/{id}`. Read `GET /status` or `GET /models` and sign out with
`POST /logout`. The server handles the token exchange and refresh. Clients
receive no OAuth tokens.

The server uses `aws-lc-rs` for secure randomness and the PKCE digest,
`base64` for URL-safe encoding and `form_urlencoded` for OAuth parameters.
`jsonwebtoken` verifies the signed identity against OpenAI's public keys.
HTTPS uses the existing `ureq` client with Rustls enabled. The server saves
credentials atomically with `tempfile`. Both clients launch the system
browser through `open`.

## Check changes

Run `./check.sh` for formatting, native setup, Clippy and tests. If the Rust tools are missing,
install them with `rustup component add rustfmt clippy`.

Every package inherits the workspace lints. The compiler forbids unsafe code and rejects ignored
must-use values such as `Result`. Release builds panic on integer overflow.
Clippy also flags common panic paths, lossy casts, unfinished code and
unnecessary allocations. Tests can use `.expect()` with a helpful message.

Use `./check.sh --deps` to include dependency checks before building.
This checks [RustSec advisories](https://rustsec.org/) and rejects wildcard
versions, unapproved Git sources and registries outside crates.io.
Install the CI version locally with `cargo install --locked cargo-deny --version 0.20.2`.

## Automatic checks

- **Git** runs checks on a temporary copy of the staged files, even with
  `git commit --no-verify`. Changes to the setup script, any `Cargo.toml`, `Cargo.lock` or `deny.toml`
  also trigger the dependency scan. In a new clone, enable the hook once with
  `git config --local core.hooksPath .githooks`.
- **Codex** checks uncommitted Rust changes at the end of a turn. In the
  Codex CLI, review and trust the project's [Stop hook](.codex/hooks.json)
  with `/hooks`. It needs Python 3. A failure prompts one fix attempt.
  If the checks still fail, Codex shows a warning and Git still checks the commit.
- **GitHub Actions** runs `./check.sh --deps` on pull requests and merge groups.
  New commits cancel older runs for the same ref. Branch pushes alone do not
  start a second job. On `main`, changes to Cargo manifests, the lockfile,
  Cargo configuration, the toolchain, native setup or the workflow run the
  checks to refresh the dependency cache for future pull requests. Use a PR
  for ordinary source changes since direct source-only pushes skip hosted CI.
  To block merges on GitHub, require the **Rust checks** job in the branch
  rules and restrict who can change the workflow and checks.

CI verifies the SHA-256 digest of the prebuilt Linux `cargo-deny` release
before extraction. Update the version and checksum together. The cache holds
compiled dependencies and the native archive. Every run still checks current
advisories and formatting, then lints and tests the workspace.

The [agent instructions](AGENTS.md) follow the [Clippy lint guide](https://doc.rust-lang.org/stable/clippy/lints.html),
[ANSSI's secure Rust guidelines](https://anssi-fr.github.io/rust-guide/print.html#error-handling)
and [Microsoft's guidance on lint exceptions](https://microsoft.github.io/rust-guidelines/guidelines/universal/index.html#M-LINT-OVERRIDE-EXPECT).
