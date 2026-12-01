# cch mod for Claude Code

The hermit crab of [cch](https://github.com/campos2504/cch) inside Claude Code. cch moves a conversation
between Claude accounts the way a hermit crab moves between shells; this mod shows which shell the chat
lives in and how full it is.

- **The crab moves in:** when a chat opens, the pixel crab of the cch CLI walks up to its conch above
  the prompt and says which shell (account) it moved into.
- **Band above the prompt:** `▚▞ shell 3 work ◕‿◕ · cozy and roomy │ 5h ▰▰▱▱▱ 41% ↻2h10 │ 7d ▱▱▱▱▱ 18%`, green,
  yellow or red as the shell fills up (roomy, snug, tight, full).
- **Helpful when it gets tight:** past 85% the band names another shell with room, from cch's usage
  cache (`shell 2 work has room: cch 2 -c`); toasts at 90%, when the shell is full, and when it is roomy again.
- **MCP servers:** after `claude mcp add` it reminds you that cch takes the server to your other shells.
- **`/conch`:** the crab beside `cch usage`; also `/conch mcp`, `/conch doctor`, `/conch sync`.

The band only shows in chats opened by cch (`cch 3`, `cch auto`, ...).

## Install

```
cch mod install
```

or, at a Claude Code prompt: `/plugin install cch --marketplace campos2504/cch`.
Remove it with `cch mod uninstall`.
