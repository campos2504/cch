// cch (= c(on)ch): a hermit crab moves between shells (Claude accounts) and keeps the conversation.
// In Claude Code the crab walks into its conch when a chat opens, then a band above the prompt says
// which shell the chat lives in and how roomy it is. When the shell gets tight it already knows which
// other shell has room, and /conch looks around every shell (usage, mcp, doctor, sync).
import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register, SessionRateLimit } from 'claude-code'

import type { CchFace, CchFrame, CchRoomy, CchShell, CchWindow } from '../types'

const shell = atom({ plugin: 'cch', key: 'shell' } as const, null)
const fiveHour = atom({ plugin: 'cch', key: 'fiveHour' } as const, null)
const sevenDay = atom({ plugin: 'cch', key: 'sevenDay' } as const, null)
const roomy = atom({ plugin: 'cch', key: 'roomy' } as const, null)
const frame = atom({ plugin: 'cch', key: 'frame' } as const, null)
const body = atom({ plugin: 'cch', key: 'body' } as const, '#D97757')

const ORANGE = '#D97757'
const CRAB = '▚▞'

/* ---------------- the crab and its conch, in pixels (same drawings as the cch CLI) ---------------- */

const POSES = [
  ['O.O.........', 'OoO.........', '.O..W..W....', '.O..E..E....', '.O..o..o..O.', '.OOOOOOOOOO.', '..OOOOOOOO..', '..OoOOOOoO..', '...OOOOOO...', '..o.o..o.o..'],
  ['............', 'O.O.........', 'OoO.W..W....', '.O..E..E....', '.O..o..o..O.', '.OOOOOOOOOO.', '..OOOOOOOO..', '..OoOOOOoO..', '...OOOOOO...', '.o.o..o.o...'],
  ['O.O.........', 'OoO.........', '.O..........', '.O..E..E....', '.O..o..o..O.', '.OOOOOOOOOO.', '..OOOOOOOO..', '..OoOOOOoO..', '...OOOOOO...', '..o.o..o.o..'],
]
// the conch has a face: eyes on rows 6-7 at columns 3 and 8, a mouth on rows 8-9 at columns 4-8
const CONCH = ['.....bbbbb.....', '...bbSSSSSbb...', '..bSSsbbbsSSb..', '.bSSsbSSSbsSSb.', '.bSSsbSbbsSSSb.', 'bSSSSsbbsSSSSSb', 'bSSSSSSSSSSSSb.', 'bSSSSSSSSSSSSb.', 'bSSSSSSSSSSSb..', '.bSSSSSSSSSb...', '..bbbbbbbbb....', '...............']
/** Each eye, 2x2: the top row then the bottom row. */
const EYES: Record<string, string> = { left: 'WWEW', right: 'WWWE', center: 'WWEE', blink: 'SSbb', happy: 'bbSS', dizzy: 'EWWE' }
/** The mouth, 5 wide: the top row then the bottom row. */
const MOUTHS: Record<string, string> = { smile: 'b...b.bbb.', flat: '......bbb.', worried: '.bbb.b...b', o: '..b....b..', grin: 'bbbbb.bbb.' }
/** How the conch looks: eyes and mouth. */
const FACES: Record<CchFace, [string, string]> = {
  miss: ['left', 'worried'],
  peek: ['left', 'o'],
  near: ['left', 'smile'],
  joy: ['happy', 'grin'],
  blink: ['blink', 'smile'],
  roomy: ['center', 'smile'],
  snug: ['center', 'flat'],
  tight: ['right', 'worried'],
  full: ['dizzy', 'o'],
}
const CONCH_X = 17
const REST = 9
/** Crab colors, as the CLI picks one for the crab moving in. */
const BODIES = ['#569CD6', '#6ABE6E', '#AA78DC', '#E6BE50', '#E678AA', ORANGE]

function shadeOf(hex: string): string {
  const n = parseInt(hex.slice(1), 16)
  const c = (v: number) => Math.floor((v * 3) / 4).toString(16).padStart(2, '0')
  return `#${c(n >> 16)}${c((n >> 8) & 255)}${c(n & 255)}`
}

type Px = string | null

function scene(pose: number, x: number, color: string, face: CchFace = 'roomy'): Px[][] {
  const w = CONCH_X + CONCH[0]!.length
  const px: Px[][] = CONCH.map(() => new Array<Px>(w).fill(null))
  const crab = POSES[pose] ?? POSES[0]!
  const top = CONCH.length - crab.length
  const pal: Record<string, string> = { O: color, o: shadeOf(color), E: '#1C1C20', W: '#FAFAFA' }
  crab.forEach((row, y) =>
    [...row].forEach((c, i) => {
      const cx = x + i
      const p = pal[c]
      if (p && cx >= 0 && cx < w) px[top + y]![cx] = p
    }),
  )
  const shellPal: Record<string, string> = { S: '#F2E0C0', s: '#D6B488', b: '#784E34' }
  const art = CONCH.map(r => [...r])
  const [eyes, mouth] = FACES[face]
  const eye = EYES[eyes]!
  for (const ex of [3, 8]) for (let k = 0; k < 4; k++) art[6 + (k >> 1)]![ex + (k & 1)] = eye[k]!
  const m = MOUTHS[mouth]!
  for (let k = 0; k < 10; k++) if (m[k] === 'b') art[8 + Math.floor(k / 5)]![4 + (k % 5)] = 'b'
  const pal2: Record<string, string> = { ...shellPal, E: '#1C1C20', W: '#FAFAFA' }
  art.forEach((row, y) =>
    row.forEach((c, i) => {
      const p = pal2[c]
      if (p) px[y]![CONCH_X + i] = p
    }),
  )
  return px
}

type Span = { text: string; fg?: string; bg?: string }

/** Two pixel rows per text row with half blocks, runs of the same colors merged. */
function rows(px: Px[][]): Span[][] {
  const out: Span[][] = []
  for (let y = 0; y < px.length; y += 2) {
    const line: Span[] = []
    const top = px[y]!
    const bot = px[y + 1] ?? []
    top.forEach((t, x) => {
      const b = bot[x] ?? null
      const s: Span = t && b ? { text: '▀', fg: t, bg: b } : t ? { text: '▀', fg: t } : b ? { text: '▄', fg: b } : { text: ' ' }
      const last = line[line.length - 1]
      if (last && last.fg === s.fg && last.bg === s.bg) last.text += s.text
      else line.push(s)
    })
    out.push(line)
  }
  return out
}

/* ---------------- helpers ---------------- */

const trim = (p: string) => p.replace(/\/+$/, '')

/** "2h10", "35m", "3d" until an ISO time. */
function until(iso: string | null, now: number): string {
  if (!iso) return ''
  const ms = Date.parse(iso) - now
  if (!(ms > 0)) return ''
  const m = Math.round(ms / 60000)
  if (m < 60) return `${m}m`
  const h = Math.floor(m / 60)
  if (h < 24) return `${h}h${String(m % 60).padStart(2, '0')}`
  return `${Math.round(h / 24)}d`
}

function windowOf(limits: SessionRateLimit[], kind: string): CchWindow | null {
  const w = limits.find(l => l.kind === kind)
  return w ? { percent: w.percentUsed, resetsAt: w.resetsAt ?? null } : null
}

function bar(pct: number): string {
  const full = Math.max(0, Math.min(5, Math.round(pct / 20)))
  return '▰'.repeat(full) + '▱'.repeat(5 - full)
}

const colorOf = (pct: number) => (pct >= 85 ? 'error' : pct >= 60 ? 'warning' : 'success')

/** How the shell feels, by its fuller window. */
function feel(pct: number): CchFace {
  return pct >= 100 ? 'full' : pct >= 85 ? 'tight' : pct >= 60 ? 'snug' : 'roomy'
}
const MOODS: Record<string, [string, string]> = {
  roomy: ['◕‿◕', 'cozy and roomy'],
  snug: ['•_•', 'a snug fit'],
  tight: ['°o°', 'tight squeeze!'],
  full: ['×_×', 'full, time to move!'],
}
const mood = (pct: number) => MOODS[feel(pct)]!

const label = (s: { n: number; name: string | null }) => (s.name ? `${s.n} ${s.name}` : String(s.n))

/** cch's paths: the registry and the usage cache. */
async function paths($: EngineInterface): Promise<{ registry: string; cache: string } | null> {
  const home = await $.env.get('HOME')
  if (!home) return null
  const cfg = (await $.env.get('XDG_CONFIG_HOME')) || `${home}/.config`
  const cache = (await $.env.get('XDG_CACHE_HOME')) || `${home}/.cache`
  return { registry: `${cfg}/cch/accounts.json`, cache: `${cache}/cch/usage.json` }
}

type Registry = Record<string, { dir: string; name: string | null }>

async function registry($: EngineInterface): Promise<Registry> {
  const p = await paths($)
  if (!p) return {}
  try {
    const raw = JSON.parse(await $.fs.read(p.registry)) as Record<string, unknown>
    const out: Registry = {}
    for (const [k, v] of Object.entries(raw)) {
      const e = typeof v === 'string' ? { dir: v } : (v as { dir?: string; name?: string })
      if (e.dir) out[k] = { dir: e.dir, name: e.name ?? null }
    }
    return out
  } catch {
    return {}
  }
}

/** The account whose dir is this session's CLAUDE_CONFIG_DIR. */
async function findShell($: EngineInterface): Promise<CchShell | null> {
  const dir = await $.env.get('CLAUDE_CONFIG_DIR')
  if (!dir) return null
  for (const [k, e] of Object.entries(await registry($))) {
    if (trim(e.dir) !== trim(dir)) continue
    let email = '?'
    try {
      email = JSON.parse(await $.fs.read(`${trim(dir)}/.claude.json`))?.oauthAccount?.emailAddress ?? '?'
    } catch {}
    return { n: Number(k), name: e.name, email }
  }
  return null
}

/** The other shell with the most room, from the usage cache cch keeps (cch usage / cch auto). */
async function findRoomy($: EngineInterface, me: number): Promise<CchRoomy | null> {
  const p = await paths($)
  if (!p) return null
  let cache: Record<string, { five_hour?: number; seven_day?: number; at?: number }>
  try {
    cache = JSON.parse(await $.fs.read(p.cache))
  } catch {
    return null
  }
  const reg = await registry($)
  const now = await $.clock.now()
  let best: CchRoomy | null = null
  for (const [k, c] of Object.entries(cache)) {
    const n = Number(k)
    if (n === me || !reg[k] || c.five_hour === undefined || c.seven_day === undefined) continue
    const ageMin = Math.round((now - (c.at ?? 0)) / 60000)
    if (ageMin > 5 * 60) continue // older than a 5h window: says nothing
    const r = { n, name: reg[k]!.name, fiveHour: c.five_hour, sevenDay: c.seven_day, ageMin }
    const room = (x: CchRoomy) => Math.max(x.fiveHour, x.sevenDay)
    if (room(r) < 85 && (!best || room(r) < room(best))) best = r
  }
  return best
}

/* ---------------- what the crab notices ---------------- */

let lastFive = -1
let roomyAt = 0

async function measure($: EngineInterface, limits: SessionRateLimit[]) {
  const h5 = windowOf(limits, 'five_hour')
  const d7 = windowOf(limits, 'seven_day')
  await update($, fiveHour, () => h5)
  await update($, sevenDay, () => d7)
  const s = await read($, shell)
  if (!s || !h5) return
  const fuller = Math.max(h5.percent, d7?.percent ?? 0)
  // the other shells only matter when this one fills up, and their cache is read at most once a minute
  const now = await $.clock.now()
  if (fuller < 60) {
    roomyAt = 0
    await update($, roomy, () => null)
  } else if (now - roomyAt > 60_000) {
    roomyAt = now
    const found = await findRoomy($, s.n)
    await update($, roomy, () => found)
  }
  const r = await read($, roomy)
  const go = r ? ` Shell ${label(r)} has room: quit and run \`cch ${r.n} -c\` to keep going there.` : ' `cch auto -c` finds the roomiest one.'
  // say it once per crossing, not at every point
  if (lastFive >= 0 && lastFive < 100 && h5.percent >= 100) {
    $.ui.toast(`${CRAB} shell ${label(s)} is full ×_× for ${until(h5.resetsAt, now) || 'a while'}.${go}`)
  } else if (lastFive >= 0 && lastFive < 90 && h5.percent >= 90) {
    $.ui.toast(`${CRAB} shell ${label(s)} is getting tight °o° (5h ${Math.round(h5.percent)}%).${go}`)
  } else if (lastFive >= 85 && h5.percent < 20) {
    $.ui.toast(`${CRAB} shell ${label(s)} is roomy again ◕‿◕ (5h ${Math.round(h5.percent)}%). Make yourself at home!`)
  }
  lastFive = h5.percent
}

/** The crab walks in from the left and settles in front of its conch, then the band shrinks to one row. */
async function walkIn($: EngineInterface) {
  const steps: CchFrame[] = []
  // the conch misses its crab, peeks at the one coming, grins when it moves in, then blinks
  for (let k = 0; k < 4; k++) steps.push({ x: -13, pose: 0, face: 'miss' })
  for (let k = 0; k <= 11; k++) steps.push({ x: -13 + 2 * k, pose: k % 2, face: k < 6 ? 'peek' : 'near' })
  steps.push({ x: REST, pose: 0, face: 'joy' }, { x: REST, pose: 2, face: 'joy' }, { x: REST, pose: 0, face: 'joy' })
  for (const f of steps) {
    await update($, frame, () => f)
    await $.clock.sleep(f.pose === 2 ? 140 : 70)
  }
  await $.clock.sleep(900)
  await update($, frame, () => ({ x: REST, pose: 2, face: 'blink' }))
  await $.clock.sleep(160)
  await update($, frame, () => ({ x: REST, pose: 0, face: 'roomy' }))
  await $.clock.sleep(900)
  await update($, frame, () => null)
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    await $.command.register({
      name: 'conch',
      description: 'cch: look around every shell (usage), or mcp, doctor, sync',
      argumentHint: '[usage|mcp|doctor|sync]',
    })
    // the files and the usage are read after the session is up, so the crab never holds up the start
    void (async () => {
      const s = await findShell($)
      await update($, shell, () => s)
      if (!s) return
      const now = await $.clock.now()
      await update($, body, () => BODIES[now % BODIES.length]!)
      lastFive = -1
      roomyAt = 0
      void walkIn($)
      await measure($, (await $.session.usage()).rateLimits)
    })().catch(() => {})
    return started
  })

  on('session.measure', async ($, e, next) => {
    if (e.changed.includes('rateLimits')) await measure($, e.rateLimits)
    return next(e)
  })

  // an MCP server added here travels to the other shells with cch
  on('tool.call', { tool: 'Bash' }, async ($, e, next) => {
    const ran = await next(e)
    const cmd = String((e as { command?: unknown }).command ?? '')
    if (/\bclaude\s+mcp\s+(add|remove)/.test(cmd) && (await read($, shell))) {
      $.ui.toast(`${CRAB} noted. cch takes MCP servers along to your other shells the next time it opens them (or /conch sync now).`)
    }
    return ran
  })

  on('command.run', { command: 'conch' }, async ($, e) => {
    const sub = e.args.trim().split(/\s+/)[0] || 'usage'
    if (!['usage', 'mcp', 'doctor', 'sync'].includes(sub)) {
      return {
        text: [
          `${CRAB} /conch          usage of every shell (account)`,
          `${CRAB} /conch mcp      MCP servers and which shells have them`,
          `${CRAB} /conch doctor   check logins, links and MCP servers`,
          `${CRAB} /conch sync     take settings, plugins and MCP servers to every shell now`,
          '',
          'To move this chat to another shell: quit, then `cch N -c` (or `cch auto -c` for the roomiest).',
        ].join('\n'),
      }
    }
    try {
      const r = await $.process.run(['cch', sub], { timeoutMs: 90_000, env: { NO_COLOR: '1' } })
      const out = (r.stdout + r.stderr).replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '').trimEnd()
      const s = await read($, shell)
      if (sub === 'usage' && s) await measure($, (await $.session.usage()).rateLimits)
      const here = s ? `This chat lives in shell ${label(s)}.` : 'This chat was not opened by cch.'
      const tip = sub === 'usage' ? ' To move it: quit, then `cch N -c`, or `cch auto -c` for the roomiest.' : ''
      return { text: '```\n' + out + '\n```\n' + here + tip }
    } catch (err) {
      return { text: `${CRAB} I could not run \`cch ${sub}\` (${String(err)}). Is cch on your PATH? brew install campos2504/tap/cch` }
    }
  })

  // /conch output: the crab in front of its conch, waving, beside the answer
  on('ui.render', { component: 'CommandOutput', props: { command: 'conch' } }, async ($, e, next) => {
    if (e.props.isErrored) return next(e)
    const { Box, Text, Markdown } = $.ui.resolve(e)
    const worst = Math.max((await read($, fiveHour))?.percent ?? 0, (await read($, sevenDay))?.percent ?? 0)
    const pic = rows(scene(0, REST, await read($, body), feel(worst)))
    return (
      <Box flexDirection="column">
        <Box flexDirection="row">
          <Box flexDirection="column">
            {pic.map((line, i) => (
              <Text key={`p${i}`}>
                {line.map((sp, j) => (
                  <Text key={`s${j}`} color={sp.fg} backgroundColor={sp.bg}>
                    {sp.text}
                  </Text>
                ))}
              </Text>
            ))}
          </Box>
          <Box flexDirection="column" marginLeft={2} justifyContent="flex-end">
            <Text>
              <Text color={ORANGE} bold>c</Text>
              <Text dimColor>on</Text>
              <Text color={ORANGE} bold>ch</Text>
            </Text>
            <Text dimColor>same conversation, any shell</Text>
          </Box>
        </Box>
        <Markdown text={e.props.text} />
      </Box>
    )
  })

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const s = await read($, shell)
    if (e.props.hasSurvey || !s) return next(e)
    const { Box, Text } = $.ui.resolve(e)
    const f = await read($, frame)
    const color = await read($, body)

    // the walk-in: the crab and its conch, with a hello beside them
    if (f && e.props.maxRows >= 6 && (e.props.bodyColumns ?? 80) >= 60) {
      const pic = rows(scene(f.pose, f.x, color, f.face))
      const settled = f.x === REST
      return (
        <Box flexDirection="row">
          <Box flexDirection="column">
            {pic.map((line, i) => (
              <Text key={`p${i}`}>
                {line.map((sp, j) => (
                  <Text key={`s${j}`} color={sp.fg} backgroundColor={sp.bg}>
                    {sp.text}
                  </Text>
                ))}
              </Text>
            ))}
          </Box>
          <Box flexDirection="column" marginLeft={2} justifyContent="flex-end">
            <Text>
              <Text color={ORANGE} bold>c</Text>
              <Text dimColor>on</Text>
              <Text color={ORANGE} bold>ch</Text>
            </Text>
            <Text dimColor>{settled ? `moved into shell ${label(s)} · ${s.email}` : 'a crab is looking for a shell…'}</Text>
            {settled ? <Text color={ORANGE}>home sweet shell!</Text> : null}
          </Box>
        </Box>
      )
    }

    const h5 = await read($, fiveHour)
    const d7 = await read($, sevenDay)
    const r = await read($, roomy)
    const now = await $.clock.now()
    const narrow = (e.props.bodyColumns ?? 80) < 72
    const fuller = Math.max(h5?.percent ?? 0, d7?.percent ?? 0)
    const win = (name: string, w: CchWindow | null) =>
      w === null ? null : (
        <Text>
          <Text dimColor> │ {name} </Text>
          <Text color={colorOf(w.percent)}>
            {narrow ? '' : `${bar(w.percent)} `}
            {Math.round(w.percent)}%
          </Text>
          {narrow || !until(w.resetsAt, now) ? null : <Text dimColor> ↻{until(w.resetsAt, now)}</Text>}
        </Text>
      )
    const hint =
      fuller < 85 ? null : r ? (
        <Text color={ORANGE}> · shell {label(r)} has room: cch {r.n} -c</Text>
      ) : (
        <Text color={ORANGE}> · cch auto -c</Text>
      )
    return (
      <Box>
        <Text>
          <Text color={color} bold>{CRAB}</Text>
          <Text bold> shell {label(s)}</Text>
          {h5 ? <Text color={colorOf(fuller)}> {mood(fuller)[0]}</Text> : null}
          {narrow ? null : <Text dimColor> · {h5 ? mood(fuller)[1] : s.email}</Text>}
          {win('5h', h5)}
          {win('7d', d7)}
          {hint}
        </Text>
      </Box>
    )
  })
}
