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

/** The conch's expression. */
export type CchFace = 'miss' | 'peek' | 'near' | 'joy' | 'blink' | 'roomy' | 'snug' | 'tight' | 'full'

/** One frame of the crab walking into its conch: x of the crab, which drawing, and the conch's face. */
export type CchFrame = { x: number; pose: number; face?: CchFace }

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
