import '@testing-library/jest-dom/vitest'
import { cleanup } from '@testing-library/react'
import { afterAll, afterEach, beforeAll, vi } from 'vitest'
import { server } from '@/mocks/node'
import { resetMockDb } from '@/mocks/handlers'
import i18n from '@/i18n'

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}

// jsdom lacks these browser APIs that Radix and the shell use. Pure node tests skip them.
function installBrowserStubs() {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    // Tests run at a desktop width.
    value: (query: string) => ({
      matches: query.includes('min-width: 64rem') || query.includes('min-width: 48rem'),
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  })
  globalThis.ResizeObserver ??= ResizeObserverStub as unknown as typeof ResizeObserver
  Element.prototype.scrollIntoView ??= vi.fn()
  Element.prototype.hasPointerCapture ??= () => false
  Element.prototype.releasePointerCapture ??= () => {}
  // jsdom has no canvas: say so quietly (it would log "not implemented"); the mesh graph then runs headless.
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext
}

const browser = typeof window !== 'undefined'
if (browser) installBrowserStubs()

beforeAll(() => server.listen({ onUnhandledRequest: 'error' }))
afterEach(async () => {
  server.resetHandlers()
  resetMockDb()
  if (!browser) return
  cleanup()
  localStorage.clear()
  await i18n.changeLanguage('en')
})
afterAll(() => server.close())
