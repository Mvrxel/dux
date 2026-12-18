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
