export default definePlugin("ci", {
  durations: operation({
    input: t.object({ branch: t.string() }),
    output: t.array(t.number()),
    async run({ branch }, { fs }) {
      const { text } = await fs.read("reports/builds.json")
      /** @type {{ ok: boolean, branch: string, seconds: number }[]} */
      const builds = JSON.parse(text)
      return builds
        .filter(build => build.ok && build.branch === branch)
        .map(build => build.seconds)
    }
  })
})
