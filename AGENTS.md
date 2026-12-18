# dux principles

- Keep the server authoritative. It owns run state, history, scheduling, approvals, cancellation and effects. Work must continue when every client disconnects.
- Keep clients replaceable. The CLI, desktop and terminal UI use the same versioned commands and live events that other interfaces can use. Clients render snapshots and send intent. Never import workflow logic or open the database from a client.
- Build features as plugins. Built-ins use the same typed extension points as replacements. Keep workflow decisions deterministic, with an explicit input and proposed action. The host checks capabilities, validates transitions and performs effects. A plugin cannot grant itself permission.
- Keep SQLite local to the server. Give mutable state one owner, commit history with each transition before publishing, and recover incomplete runs on startup. A retried request or competing approval must never repeat an effect.
- Bound queues and payloads. A slow reader must be able to recover from a current snapshot without delaying execution. Never hold a lock across an await or slow I/O.
- Test workflow decisions offline and test the public protocol across clients, including disconnects, stale approvals and restarts. Keep third-party execution isolated from trusted built-ins.
- Keep names of reference projects out of comments, commits and pull requests. Describe the behavior in dux.

# Verify dux

- For desktop changes, use [verify-dux](.agents/skills/verify-dux/SKILL.md) and run `./scripts/verify-dux.py --desktop`. Inspect the PNGs, JSON trees and `actions.txt`. Run the [desktop checks](DEVELOPMENT.md#verify-the-desktop) locally. Keep the desktop build out of GitHub Actions.
- For terminal or workflow changes, use [verify-dux](.agents/skills/verify-dux/SKILL.md). Run `./scripts/verify-dux.py` from the checkout to build dux, exercise both offline workflows in a private profile and capture the live terminal. Use `--text-only` when screenshots are unnecessary.
- Inspect the relevant PNGs, terminal text and `actions.txt` in the printed `target/verify-dux-*/` directory. Report what you exercised and link the evidence. The skill includes custom keyboard and terminal size checks.

# Rust development

- Keep workspace packages under `packages/`. Inherit the workspace lints and dependency versions. Use `cargo test -p <package>` for focused checks.
- Run `./check.sh` before finishing. Fix the cause of failures. Keep hooks, checks and lint levels intact. Never bypass them to commit.
- When dependencies change, review the lockfile diff and run `./check.sh --deps`. Explain why each new dependency is needed.
- Prefer simple functions, borrowed inputs and standard library types. Add abstractions or clones only when they solve a concrete problem.
- Return `Result` for operations that can fail. Use `?` or handle the error, preserving its cause. Avoid hiding failures behind defaults or discarded results.
- Use iterators or `.get()` for variable indices, `TryFrom` for narrowing conversions and checked arithmetic when input could overflow.
- Test observable behavior, including errors and boundary cases. In tests, use `.expect("…")` with a message describing why success is required.
- For a genuine lint false positive, put `#[expect(lint_name, reason = "…")]` on the smallest affected item and explain the invariant. Never suppress a whole module or crate to pass checks.
