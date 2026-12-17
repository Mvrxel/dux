# Developing dux

dux uses the [official OpenTUI bindings](https://opentui.com/docs/bindings/rust).

## Run

Use stable Rust and Python 3.11 or newer. From a fresh checkout, run

```sh
python3 scripts/setup-opentui.py
cargo run
```

After setup, `cargo run` is enough. Press **Ctrl+D** to toggle dev tools
or **Cmd+D** if your terminal forwards Command keys. Press **Ctrl+C** to quit.

The setup script downloads the matching native library from the
[OpenTUI release](https://github.com/anomalyco/opentui/releases/tag/v0.9.18),
checks its SHA-256 digest and extracts it into `.opentui/`. It caches the
archive for the Git hook. To use your own matching library, set
`OPENTUI_LIB_DIR` to its absolute directory.

The prebuilt library includes LGPL-licensed FFmpeg. Before distributing a
binary, follow [OpenTUI's linking and distribution instructions](https://opentui.com/docs/bindings/rust/install)
and include the notices and relinking information from the native archive.

## Dev tools

Open dev tools in the main view or `dux watch` with at least 42 columns and
18 rows. Use **←** and **→** to switch panels and **Esc** to close. **↑**
and **↓** still scroll the chat.

- **Performance** shows OpenTUI's frame rate, timings and updated cell counts.
- **Activity** shows the last nine updates this terminal received, newest
  first, with elapsed time since the view opened. It keeps recording while
  the tools are closed. Use the run history for steps between snapshots.

To add a panel, build an OpenTUI widget and register it alongside Activity
in [`packages/tui/src/dev_tools.rs`](packages/tui/src/dev_tools.rs) with
`Panel::widget("My panel", &body, my_panel(app))`. The widget can subscribe
to a typed message with `app.on_message` and receive updates from a producer
through `app.proxy()`. Keep any history bounded. Use the existing snapshot
stream for run data and keep database access on the server.

## Workspace

The root Cargo workspace builds one `dux` executable. Each package can also be
checked and tested on its own, for example with `cargo test -p dux-server`.

| Directory | Package | Responsibility |
| --- | --- | --- |
| [packages/cli](packages/cli) | `dux` | Commands, server startup and live integration tests |
| [packages/client](packages/client) | `dux-client` | HTTP requests and live subscriptions |
| [packages/local](packages/local) | `dux-local` | Profile paths, locks and server discovery files |
| [packages/protocol](packages/protocol) | `dux-protocol` | Shared command and snapshot types |
| [packages/server](packages/server) | `dux-server` | HTTP routes, execution, approvals and SQLite |
| [packages/tui](packages/tui) | `dux-tui` | Terminal views and input |
| [packages/workflows](packages/workflows) | `dux-workflows` | Built-in workflow plugins and their proposed actions |

Add a library with `cargo new --lib --name dux-example packages/example`.
Cargo discovers it through `packages/*`. Declare shared versions and local
paths in the root `[workspace.dependencies]` and enable only the dependencies
each package uses with `dependency-name.workspace = true`. Keep one root lockfile.

## Try a live workflow

This first demo turns a goal and optional steps into a Markdown handoff.
It runs entirely offline. The author and reviewer are deterministic rules.
They do not call a model, edit the checkout or execute shell commands.

Run `cargo run` to open the chat. Write the goal and its steps, then press **Enter**.

```text
Keep tasks alive; Save work locally
```

The chat follows the newest run. Press **Ctrl+T** to read its updates and
**Ctrl+O** to read the draft. Scroll with the arrow keys. Once the handoff is
waiting, reply `y` to approve it or `n` to reject it. Any other message starts
a new task. Press **Ctrl+C** at any point to detach. The run continues.

Every step also works from another terminal in this checkout. Use the printed
run number in place of `1` below.

```sh
cargo run -- start "Keep tasks alive; Save work locally"
cargo run -- watch 1
cargo run -- show 1
cargo run -- approve 1
cargo run -- export 1
```

`watch 1` reopens that run's chat. A task sent from there opens its own chat.

Use `reject 1` to decline instead. The first valid decision wins. Export prints
the approved Markdown to stdout. Drafts remain visible in the history.

The default `reviewed` plugin checks for a step beginning with `test`, `verify`
or `check`. It requests one revision if needed. The `solo` plugin sends the
original draft directly for approval. Set `DUX_WORKFLOW=solo` for new runs or
override it with `start --workflow reviewed "Goal; Test a retry"`. The chat
uses `DUX_WORKFLOW` too. Each run keeps its workflow. Use the same
`--request-id <UUID>` and inputs to retry a start.

## Server and SQLite

Clients start one local server per profile. Use `cargo run -- serve` to start it
in the foreground or `cargo run -- stop` to shut it down. The next launch
resumes unfinished runs. Restart the server after changing its code.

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
```

Local clients send authenticated HTTP requests under `/v1`. Submit a run to
`POST /runs` with `task`, `workflow` and `request_id`. Read `GET /runs/{id}`
or subscribe to `GET /runs/{id}/events` for server-sent events. `GET /events`
follows the latest run and returns `null` while the profile is empty.
Each connection starts with a full snapshot including the ordered history.
A slow client can skip intermediate snapshots. Reconnect for the current one.
Send the pending `approval` UUID and an `allow` boolean to
`POST /runs/{id}/decision`. Only an approved run has a `GET /runs/{id}/handoff`
export. Use `GET /health` to probe the server and `POST /stop` to shut it down.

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
