/** The cch account this chat runs on. */
export type CchShell = {
  /** Account number in cch's registry. */
  n: number
  /** The account's alias, if it has one. */
  name: string | null
  /** The account's e-mail, '?' when unknown. */
  email: string
}

/** One rate-limit window, as the band draws it. */
export type CchWindow = { percent: number; resetsAt: string | null }

/** Another shell with room, from cch's usage cache. */
export type CchRoomy = { n: number; name: string | null; fiveHour: number; sevenDay: number; ageMin: number }

/** One frame of the crab walking into its conch: x of the crab and which drawing. */
export type CchFrame = { x: number; pose: number }

declare module 'claude-code' {
  interface PluginState {
    cch: {
      shell: CchShell | null
      fiveHour: CchWindow | null
      sevenDay: CchWindow | null
      roomy: CchRoomy | null
      frame: CchFrame | null
      body: string
    }
  }
}
