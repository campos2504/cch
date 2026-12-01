import { expect, test } from 'claude-code/testing'

const ENV: Record<string, string> = { HOME: '/h', CLAUDE_CONFIG_DIR: '/acc/3' }
const FILES: Record<string, string> = {
  '/h/.config/cch/accounts.json': JSON.stringify({ '2': { dir: '/acc/2', name: 'work' }, '3': { dir: '/acc/3' } }),
  '/acc/3/.claude.json': JSON.stringify({ oauthAccount: { emailAddress: 'me@x' } }),
  '/h/.cache/cch/usage.json': JSON.stringify({ '2': { five_hour: 5, seven_day: 10, at: Date.now() } }),
}

function engine(on: any, pct: number, sleeps: boolean) {
  on('clock.now', () => ({ value: Date.now() }))
  on('clock.sleep', () => (sleeps ? new Promise(() => {}) : { value: undefined }))
  on('env.get', (_: unknown, e: any) => ({ value: ENV[e.name ?? e] }))
  on('fs.read', (_: unknown, e: any) => {
    const f = FILES[e.path ?? e]
    if (f === undefined) throw new Error('ENOENT')
    return { value: f }
  })
  on('command.register', () => ({ value: { command: 'conch' } }))
  on('session.usage', () => ({
    value: { startedAt: 0, context: {}, rateLimits: [{ kind: 'five_hour', percentUsed: pct }, { kind: 'seven_day', percentUsed: 40 }] },
  }))
  on('session.start', (_: unknown, e: any) => ({ cwd: e.cwd }))
}

const BAND = { plugin: 'cch', component: 'AbovePrompt', requestId: 'band' } as const
const props = { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10, bodyColumns: 100 }

test('the crab walks in when the chat opens', async ($, on) => {
  engine(on, 10, true)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...BAND, surface, props } as any)
    expect(await ui.find({ type: 'Text', text: /looking for a shell/ })).toBeTruthy()
    await ui.unmount()
  }
})

test('then the band shows the shell and points to a roomier one', async ($, on) => {
  engine(on, 92, false)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...BAND, surface, props } as any)
    expect(await ui.find({ type: 'Text', text: /shell 2 work has room: cch 2 -c/ })).toBeTruthy()
    expect(await ui.find({ type: 'Text', text: /tight squeeze/ })).toBeTruthy()
    await ui.unmount()
  }
})

test('/conch draws the crab beside the answer', async ($, on) => {
  engine(on, 10, false)
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ plugin: 'cch', component: 'CommandOutput', requestId: 'm1', surface,
      props: { command: 'conch', args: '', text: 'hello shells', isErrored: false } } as any)
    expect(await ui.find({ type: 'Text', text: /same conversation, any shell/ })).toBeTruthy()
    await ui.unmount()
  }
})
