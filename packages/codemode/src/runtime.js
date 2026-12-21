(async (message, exchange) => {
  const { source, input, api, plugin } = JSON.parse(message)
  const AsyncFunction = Object.getPrototypeOf(async () => {}).constructor
  const bindings = Object.create(null)
  const invoke = async (name, args) => {
    const reply = JSON.parse(exchange(JSON.stringify({ call: { name, args } })))
    if ("error" in reply) throw new Error(reply.error)
    return reply.value
  }
  for (const key of Object.keys(api)) {
    const [namespace, method] = key.split(".")
    const group = bindings[namespace] ??= Object.create(null)
    group[method] = (...args) => invoke(key, args)
  }
  if (plugin !== null) {
    const definePlugin = (name, operations) => typeof name === "object" ? name : ({ apiVersion: 1, name, operations })
    const operation = def => def
    const t = {
      string: () => "string", number: () => "number", boolean: () => "boolean",
      array: element => [element], object: fields => fields
    }
    const load = new Function("definePlugin", "operation", "t",
      '"use strict"; return (' + source.trim().replace(/^export\s+default\s+/, "").replace(/;$/, "") + ')')
    const { apiVersion, name, operations = {}, hooks = {} } = load(definePlugin, operation, t)
    if (!plugin) {
      new AsyncFunction(name, '"use strict";')
      return JSON.stringify({ apiVersion, name, operations, hooks: Object.keys(hooks) })
    }
    const result = plugin.startsWith("hook:") ? await hooks[plugin.slice(5)](input) : await operations[plugin].run(input, bindings)
    return JSON.stringify(result ?? null)
  }
  bindings.api = (name = "") => {
    if (Object.hasOwn(api, name)) return api[name]
    return Object.keys(api).filter(key => !name || key.startsWith(name + "."))
  }
  if (bindings.agent) {
    const { spawn, steer, result } = bindings.agent
    bindings.agent.spawn = async options => {
      const id = await spawn(options)
      return { id, steer: text => steer(id, text), result: () => result(id) }
    }
  }
  if (bindings.tasks?.propose) bindings.tasks.propose = step => ({ $propose: step })
  for (const kind of ["wait", "complete", "fail", "block"]) {
    if (bindings.tasks?.[kind]) bindings.tasks[kind] = options => ({ $dux: { ...options, kind } })
  }
  if (bindings.chat?.reply) bindings.chat.reply = (parts, options) => ({ $dux: { to: options?.to, kind: "reply", parts } })
  const run = new AsyncFunction("input", ...Object.keys(bindings), '"use strict";\n' + source)
  return JSON.stringify((await run(input, ...Object.values(bindings))) ?? null)
})
