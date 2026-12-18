/** Globals provided to a plugin running in a fresh dux worker. */
interface DuxSchema<T> {
  readonly __type?: T
}

type DuxValue<S> = S extends DuxSchema<infer T> ? T : never

declare const t: {
  string(): DuxSchema<string>
  number(): DuxSchema<number>
  boolean(): DuxSchema<boolean>
  array<T>(element: DuxSchema<T>): DuxSchema<T[]>
  object<T extends Record<string, DuxSchema<unknown>>>(
    fields: T
  ): DuxSchema<{ [K in keyof T]: DuxValue<T[K]> }>
}

interface DuxPluginContext {
  readonly fs: {
    read(path: string): Promise<{ path: string, text: string, hash: string }>
    glob(pattern: string): Promise<string[]>
    search(query: string, options?: { glob?: string }): Promise<{
      path: string, line: number, text: string
    }[]>
  }
}

interface DuxOperation<I, O> {
  input: DuxSchema<I>
  output: DuxSchema<O>
  run(input: I, context: DuxPluginContext): NoInfer<O> | Promise<NoInfer<O>>
}

declare function operation<I, O>(definition: DuxOperation<I, O>): DuxOperation<I, O>

declare function definePlugin<
  T extends Record<string, DuxOperation<unknown, unknown>>
>(name: string, operations: T): { name: string, operations: T }
