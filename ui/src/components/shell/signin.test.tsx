import { describe, expect, it, vi } from 'vitest'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { server } from '@/mocks/node'
import { renderApp } from '@/test/render'

describe('Broker sign-in', () => {
  it('shows the sign-in page without a session and starts the Broker sign-in', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    const logins: unknown[] = []
    server.use(
      http.get('/auth/session', () => HttpResponse.json({ error: 'session unavailable' }, { status: 401 })),
      http.get('/auth/providers', () => HttpResponse.json({ providers: ['company'] })),
      http.post('/auth/login', async ({ request }) => {
        logins.push(await request.json())
        return HttpResponse.json({ authorization_url: 'https://broker.example/oauth/authorize?id=1' })
      }),
    )
    const assign = vi.fn()
    vi.stubGlobal('location', { ...window.location, assign })
    renderApp('/hub')
    await userEvent.setup().click(await screen.findByRole('button', { name: 'Sign in with company' }))
    expect(logins).toEqual([{ provider: 'company' }])
    expect(assign).toHaveBeenCalledWith('https://broker.example/oauth/authorize?id=1')
    // Nothing of the app shows before signing in.
    expect(screen.queryByRole('navigation', { name: /main/i })).not.toBeInTheDocument()
    vi.unstubAllGlobals()
  })
})

describe('Broker session that ends while the app is open', () => {
  it('replaces the app with the sign-in page after a read answers 401', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    let signedIn = true
    server.use(
      http.get('/auth/session', () =>
        signedIn
          ? HttpResponse.json({ provider: 'company', username: 'ana.souza', subject: 's', expires_at: null })
          : HttpResponse.json({ error: 'session unavailable' }, { status: 401 }),
      ),
      http.get('/auth/providers', () => HttpResponse.json({ providers: ['company'] })),
      http.post('/api/hub/installed/native', () => {
        signedIn = false
        return HttpResponse.json({ error: 'session unavailable' }, { status: 401 })
      }),
    )
    renderApp('/hub/installed')
    expect(await screen.findByRole('button', { name: 'Sign in with company' })).toBeInTheDocument()
  })
})
