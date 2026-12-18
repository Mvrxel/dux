# dux plugins

Copy [ci.js](ci.js) to the `plugins` directory in your dux profile and restart
the server. The default profile is `$XDG_STATE_HOME/dux` or
`~/.local/state/dux`. Set `DUX_HOME` to choose another profile.

A plugin file exports one `definePlugin` expression. Its first argument is
a JavaScript identifier beginning with a lowercase ASCII letter. Use a
unique namespace. The second argument maps method names to operations.
Include [plugin.d.ts](plugin.d.ts) in your editor's TypeScript project for
type inference. Plain JavaScript runs directly, with no build step or imports.

The host reads the descriptor in an isolated worker at startup, then checks
each input and result against its declared schema. Object fields are required
and extra keys are rejected. The host gives each invocation a fresh worker
and the three read operations in `DuxPluginContext`. An operation can only
request data from the calling project's workspace. Keep plugin code and
its inputs free of credentials. Run history stores returned data locally.

Try a file named `reports/builds.json` in your project containing
`[{"branch":"main","ok":true,"seconds":84}]`, then run these commands.

```sh
dux code 'return api("ci")'
dux code 'return api("ci.durations")'
dux code 'return await ci.durations({branch:"main"})'
```

The last command returns `[84]`. Each plugin registers methods in the same
catalog used for built-in operations. The model still sees one tool.

## Hooks

Use [plugin-hooks.d.ts](plugin-hooks.d.ts) for versioned hooks. Copy
[later.js](later.js) or [project-auth.js](project-auth.js) into the profile
plugin directory. Give each plugin only the hooks it needs in the profile's
`grants.json`, then restart the server.

```json
{
  "later": ["message.delivery"],
  "projectAuth": ["context.rank", "agent.settled"]
}
```

Check active grants with `dux capabilities`. An ungranted hook receives no
events. Hooks run as isolated functions with a bounded input, no host methods,
and a three-second worker timeout.

- `context.rank` receives the message text and a shortlist of topic IDs and
  titles. Return known IDs in order. The server keeps quoted evidence separate
  and falls back to its own ranking when a proposal is invalid.
- `agent.settled` receives a committed outcome. A wake request shares the
  existing Task budget. Duplicate requests coalesce before admission.
- `message.delivery` runs only on explicit selection. Set the optional
  `delivery` field in [SendMessage](client.d.ts) with the plugin name,
  mode `later`, target run ID and attempt UUID. Direct steering, approvals
  and cancellation are always immediate.

[Code Mode examples](code-examples.ts) have their own [globals](code.d.ts).
Keep them in a separate TypeScript project from plugins. To check both
environments with TypeScript 5.9, run the following in this directory.

```sh
tsc --noEmit --strict --target ES2022 --module ESNext --lib ES2022 client.d.ts code.d.ts code-examples.ts
tsc --noEmit --strict --allowJs --checkJs --target ES2022 --module ESNext --lib ES2022 plugin.d.ts plugin-hooks.d.ts project-auth.js later.js ci.js plugin-types.test.ts
```
