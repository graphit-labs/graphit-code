/**
 * A minimal EventSource for tests (jsdom has none): it reads the whole server-sent event stream
 * the mock daemon sends through fetch and dispatches its frames. No reconnection.
 */
export class FetchEventSource extends EventTarget {
  static readonly CONNECTING = 0
  static readonly OPEN = 1
  static readonly CLOSED = 2
  readyState = FetchEventSource.CONNECTING
  private readonly controller = new AbortController()

  constructor(readonly url: string) {
    super()
    void this.run()
  }

  private async run() {
    try {
      const response = await fetch(new URL(this.url, window.location.href).toString(), {
        headers: { Accept: 'text/event-stream' },
        signal: this.controller.signal,
      })
      if (!response.ok) return this.fail()
      this.readyState = FetchEventSource.OPEN
      const text = await response.text()
      for (const frame of text.split('\n\n')) {
        if (this.readyState === FetchEventSource.CLOSED) return
        let type = 'message'
        const data: string[] = []
        for (const line of frame.split('\n')) {
          if (line.startsWith('event:')) type = line.slice(6).trim()
          else if (line.startsWith('data:')) data.push(line.slice(5).replace(/^ /, ''))
        }
        if (data.length) this.dispatchEvent(new MessageEvent(type, { data: data.join('\n') }))
      }
    } catch {
      // Closed by the page.
    }
    this.fail()
  }

  private fail() {
    if (this.readyState === FetchEventSource.CLOSED) return
    this.readyState = FetchEventSource.CLOSED
    this.dispatchEvent(new Event('error'))
  }

  close() {
    this.readyState = FetchEventSource.CLOSED
    this.controller.abort()
  }
}
