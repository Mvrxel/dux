# Rust development

- Run `./check.sh` before finishing. Fix the cause of failures. Keep hooks, checks and lint levels intact. Never bypass them to commit.
- When dependencies change, review the lockfile diff and run `./check.sh --deps`. Explain why each new dependency is needed.
- Prefer simple functions, borrowed inputs and standard library types. Add abstractions or clones only when they solve a concrete problem.
- Return `Result` for operations that can fail. Use `?` or handle the error, preserving its cause. Avoid hiding failures behind defaults or discarded results.
- Use iterators or `.get()` for variable indices, `TryFrom` for narrowing conversions and checked arithmetic when input could overflow.
- Test observable behavior, including errors and boundary cases. In tests, use `.expect("…")` with a message describing why success is required.
- For a genuine lint false positive, put `#[expect(lint_name, reason = "…")]` on the smallest affected item and explain the invariant. Never suppress a whole module or crate to pass checks.
