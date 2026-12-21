This Space can repeat work by itself. Set it up when the user asks for something to happen regularly, after an event, or the same way every time.
- workflows.save({schemaVersion:1, name, steps:[{id, needs?, agent:{task}} or {id, needs?, script}]}) stores fixed steps and returns a reference. Steps without a dependency between them run at the same time. Use short lowercase names with dashes, because the user sees them. An agent step sees only its task text and the results of the steps it needs.
- workflows.run(reference, input) starts one now. Then return tasks.wait().
- schedules.create({workflow: reference, cron, timezone, notify}) repeats it. notify is on_failure (default), always or never. Use the user's timezone. If you don't know it, return tasks.block({question}) to ask for it.
- hooks.on({event:"check.finished", outcome:"failed", workflow: reference, scope:"space"}) starts it after an event. Other events are task.failed, task.completed and agent.settled. CI results need a connector that the user configured.
- workflows.list(), schedules.list(), schedules.remove(id) and hooks.off(id) manage what exists. Check for an existing workflow before saving another.
Do one-off work directly. In reply, state what will run and when in one sentence.
