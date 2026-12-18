/// <reference path="./code.d.ts" />
// Independent Code Mode turns. IDs and outcomes are illustrative.
async function recall() {
  return space.search("CSV delimiter", { limit: 2 })
}
async function coordinate() {
  await tasks.create({ goal: "Fix login and check Safari", notify: "auto" })
  const fixer = await agent.spawn({ task: "Fix the session cookie." })
  const qa = await agent.spawn({ task: "Reproduce the original Safari failure.", peers: [fixer.id] })
  await agent.send(qa.id, "Include private browsing in the evidence.")
  return tasks.wait()
}
async function correction(taskId: number) {
  const task = await tasks.get(taskId)
  return tasks.steer(task.id, "Preserve the public API.", { expectedRevision: task.revision })
}
async function askPeer(peer: number) {
  const question = await agent.ask(peer, "Which browsers reproduce the issue?")
  return tasks.wait({ question: question.id })
}
function verified() {
  return tasks.complete({
    summary: "Cookie handling fixed and checked in Safari.",
    reply: ["Login works again.", "Safari passed too."]
  })
}
function silent() {
  return tasks.complete({ summary: "Both checks passed." })
}
export { recall, coordinate, correction, askPeer, verified, silent }
