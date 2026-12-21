/// <reference path="./code.d.ts" />
// Independent Code Mode turns. IDs and outcomes are illustrative.
async function recall() {
  return space.search("CSV delimiter", { limit: 2 })
}
async function handOver() {
  await tasks.create({ goal: "Fix login and check Safari", notify: "auto" })
}
async function coordinate() {
  const fixer = await agent.spawn({ task: "Fix the session cookie." })
  const qa = await agent.spawn({ task: "Reproduce the original Safari failure.", peers: [fixer.id] })
  await tasks.report("The cookie path causes the failure. A fix is in progress.")
  await agent.send(qa.id, "Include private browsing in the evidence.")
  return tasks.wait()
}
async function correction(taskId: number) {
  await tasks.tell(taskId, "Preserve the public API.")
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
export { recall, handOver, coordinate, correction, askPeer, verified, silent }
