/** The results of the last pictures; older ones are dropped. */
export class Recent<V> {
  private readonly kept = new Map<string, V>()
  constructor(private readonly limit = 20) {}

  get(key: string): V | undefined {
    const value = this.kept.get(key)
    if (value !== undefined) {
      this.kept.delete(key)
      this.kept.set(key, value)
    }
    return value
  }

  set(key: string, value: V) {
    this.kept.delete(key)
    this.kept.set(key, value)
    if (this.kept.size > this.limit) this.kept.delete(this.kept.keys().next().value!)
  }
}
