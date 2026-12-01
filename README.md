<p align="center">
  <img src="assets/cch.png" width="336" alt="cch mascot: a pixel-art hermit crab next to its spiral conch, which has big eyes and a smile">
</p>

<h1 align="center">cch</h1>

<p align="center">
  <strong>Same shell, another crab.</strong><br>
  Switch Claude Code accounts without logging in again, and keep the same conversation.
</p>

<p align="center">
  <a href="https://github.com/campos2504/cch/releases/latest"><img src="https://img.shields.io/github/v/release/campos2504/cch?color=d97757" alt="Latest release"></a>
  <a href="https://github.com/campos2504/cch/actions/workflows/ci.yml"><img src="https://github.com/campos2504/cch/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/campos2504/cch" alt="MIT license"></a>
</p>

---

`cch` (short for **c**on**ch**) is a small command-line tool for people who use Claude Code with more than one subscription account. When one account hits its 5-hour or 7-day limit, you can continue the same conversation on another account with a single command, without `/logout`, `/login`, or starting over.

```sh
cch 2 -c    # continue this folder's last conversation, now on account 2
```

The conversation is the shell and stays put. The account is the crab that moves in to carry it.

## Features

- **One-command switching.** `cch 2` opens Claude Code on account 2; `cch 2 -c` continues where you left off.
- **Shared history.** Every account sees the same conversations, so `-c`, `--resume` and `/resume` work across accounts.
- **No login interruptions.** Each chat refreshes its own login, safely alongside other chats on the same account.
- **Usage overview.** `cch` shows the 5-hour and 7-day usage, reset times and login status of all accounts. Reading usage costs no tokens.
- **Your setup follows you.** Settings, `CLAUDE.md`, skills, agents, commands, plugins, mods in development, folder trust and MCP servers are the same on every account.
- **Aliases and a default account.** Refer to accounts by number or by name (`cch work`), and set a default with `cch use`.
- **Shell completions** for fish, bash and zsh, including account names and current usage.
- **Small, dependency-free binary**, written in Rust.

## Requirements

- [Claude Code](https://claude.com/claude-code) installed, with `claude` on your `PATH`.
- Linux (x86_64 or arm64) or macOS (Intel or Apple Silicon). See [Platform support](#platform-support).
- Linux (x86_64 or arm64). See [Platform support](#platform-support) for macOS and Windows.

## Installation

### Homebrew (Linux and macOS)

```sh
brew install campos2504/tap/cch
```

Completions for bash, zsh and fish are installed automatically. Upgrade with `brew upgrade cch`.

### Install script

```sh
curl -fsSL https://raw.githubusercontent.com/campos2504/cch/main/install.sh | sh
```

The script:

1. Downloads the prebuilt binary for your platform from the [latest release](https://github.com/campos2504/cch/releases/latest).
2. Installs it into `~/.local/bin`.
3. Installs shell completions for fish, bash and zsh.

If no prebuilt binary matches your platform, it builds from source with `cargo`.

To install somewhere else, set `CCH_INSTALL_DIR`:

```sh
curl -fsSL https://raw.githubusercontent.com/campos2504/cch/main/install.sh | CCH_INSTALL_DIR=/usr/local/bin sh
```

Make sure the install directory is on your `PATH`. The installer prints a warning if it is not.

### Prebuilt binaries

Download the archive for your platform from the [releases page](https://github.com/campos2504/cch/releases/latest), extract it, and move `cch` to a directory on your `PATH`.

### From source

Requires a recent stable Rust toolchain.

```sh
git clone https://github.com/campos2504/cch
cd cch
./install.sh --from-source     # or: cargo install --path .
```

### Verify the installation

```sh
cch --version
```

### Upgrade

```sh
cch upgrade
```

This checks the latest release and, if it is newer, reinstalls into the same directory. If you installed with Homebrew, use `brew upgrade cch` instead.

### Uninstall

With Homebrew: `brew uninstall cch`. Otherwise:

```sh
rm ~/.local/bin/cch
rm -f ~/.config/fish/completions/cch.fish \
      ~/.local/share/bash-completion/completions/cch \
      ~/.zfunc/_cch
rm -rf ~/.config/cch ~/.cache/cch     # account registry and usage cache
rm -rf ~/.local/share/cch             # account logins created by `cch add`
```

Your conversations live in your Claude config dir and are not affected.

## Getting started

**1. Register your accounts.** Each account gets a number and, optionally, a name. `cch add` opens the Claude login in your browser once:

```sh
cch add 1 --name personal
cch add 2 --name work
```

**2. Check usage across all accounts:**

```sh
cch
```

```
   no  name      account                 5 hours           7 days        login
 *  1  personal  me@example.com          ▰▰▰▰▱  83%  1h12  ▰▰▱▱▱  41%  4d2h  ok, 6h40
    2  work      me@work.example.com     ▱▱▱▱▱   2%  4h51  ▰▱▱▱▱  12%  6d1h  ok, 7h58
```

**3. Switch accounts and keep the conversation.** Exit the current chat, then:

```sh
cch 2 -c        # or: cch work -c
```

**4. Optionally, set a default account** so a plain `cch -c` uses it:

```sh
cch use 2
```

## Usage

```
cch [ACCOUNT] [CLAUDE OPTIONS]
cch <COMMAND> [ARGS]
```

`ACCOUNT` is an account number or name. Any other options are passed straight to `claude`, so everything Claude Code accepts works: `-c`, `--resume <id>`, `--model <name>`, and so on.

Pick the model up front with a word or a short flag (first and last letter); it becomes `--model ALIAS`, so Claude Code uses the latest version of that model:

| word | flag | model |
|---|---|---|
| `opus` | `-os` | Opus |
| `sonnet` | `-st` | Sonnet |
| `haiku` | `-hu` | Haiku |
| `fable` | `-fe` | Fable |

```
cch opus -c          # default account, Opus, continue the last conversation
cch 3 -st            # account 3, Sonnet
cch work -hu -m "hi" # account "work", Haiku, sending a message
```

### Opening a chat

| Command | Description |
| --- | --- |
| `cch 2` | Open Claude Code on account 2 |
| `cch work` | Open Claude Code on the account named `work` |
| `cch 2 -c` | Continue this folder's last conversation on account 2 |
| `cch 2 --resume` | Pick a conversation to resume on account 2 |
| `cch 2 -m "text"` | Open the chat and send a first message (`-m`, `--message`) |
| `cch 2 opus` / `cch 2 -os` | Open account 2 on the latest Opus (also `sonnet`/`-st`, `haiku`/`-hu`, `fable`/`-fe`) |
| `cch -c` | Same as above, on the default account |
| `cch auto [MODEL] [options]` | Open on the account with the most room left: the one whose fuller window (5h or 7d) is the emptiest. `cch auto -os -c` continues the conversation on Opus |

### Managing accounts

| Command | Description |
| --- | --- |
| `cch add N [-n NAME] [DIR]` | Register account `N` and log in once. `DIR` defaults to `~/.local/share/cch/accounts/N` (`-n`, `--name`) |
| `cch login N` | Log in to account `N` again |
| `cch name N NAME` | Set a name for account `N` (`cch name N -` removes it) |
| `cch use N` | Set the default account for the current Claude config dir |
| `cch unset` | Clear the default account; `claude` then uses its own login |
| `cch remove N` | Unregister account `N` (its directory is kept) |

### Information and maintenance

| Command | Description |
| --- | --- |
| `cch`, `cch usage` | Usage of all accounts (`--usage`). The default account is marked `*` |
| `cch usage --watch` | Refresh the usage table every 60 seconds (`-w`) |
| `cch mcp` | MCP servers and which accounts (and the Claude dir in use) have them |
| `cch sync` | Share settings, plugins and MCP servers with every account now, instead of when each one is opened |
| `cch doctor` | Check `claude`, the default account, logins, shared links and MCP servers; `--fix` repairs what syncing can |
| `cch roll` | Watch the conch roll across the terminal. Just for fun; plain `cch` also plays the conch worrying as its crab leaves and smiling when a new one moves in |
| `cch mod install` | Add the cch mod to Claude Code: the shell (account) and its 5h/7d usage above the prompt, a warning when it gets tight, and `/conch`. Run it again after upgrading cch; `cch mod uninstall` removes it |
| `cch completion SHELL` | Print the completion script for `fish`, `bash` or `zsh` |
| `cch version` | Print the version (`-v`, `--version`) |
| `cch upgrade` | Upgrade to the latest release (`-u`, `--upgrade`) |
| `cch help` | Show help (`-h`, `--help`) |

### Shell completions

The install script sets these up. To install them manually:

```sh
cch completion fish > ~/.config/fish/completions/cch.fish
cch completion bash > ~/.local/share/bash-completion/completions/cch
cch completion zsh  > ~/.zfunc/_cch    # requires: fpath+=~/.zfunc; autoload -U compinit && compinit
```

### Environment variables

| Variable | Description |
| --- | --- |
| `CLAUDE_CONFIG_DIR` | The Claude config dir whose conversations are used (default `~/.claude`) |
| `CCH_INSTALL_DIR` | Install directory for `install.sh` and `cch upgrade` (default `~/.local/bin`) |
| `CCH_CLAUDE` | Path to the `claude` executable (default `claude`) |
| `NO_COLOR` | Disable colors and animations |

Colors and animations are only used on an interactive terminal, so output piped to other programs stays plain.

## How it works

Each account is a Claude config dir with its own login. When you run `cch 2`:

1. **The conversation is shared.** In the account's directory, `cch` replaces the conversation entries (`projects/`, `history.jsonl`, `file-history/`, `todos/`, `plans/`, ...) and your own settings and extensions (`settings.json`, `CLAUDE.md`, `skills/`, `agents/`, `commands/`, `plugins/`, `dev-mods/`) with links to your Claude config dir. Anything that was already there is kept as `<name>.cch-bak`.
2. **Your per-folder settings are copied.** Folder trust, approved tools and MCP servers from `.claude.json` are merged into the account. MCP servers go both ways: one added (or removed) while using any account reaches the others the next time cch opens them, so `cch 4 -c` keeps the MCP servers you set up on account 3. The account's own login data is never touched.
3. **Claude Code runs with the account's directory.** `claude` starts with `CLAUDE_CONFIG_DIR` set to the account dir, so it refreshes the login by itself and coordinates with any other process using the same account.

Nothing is written to your shell environment, and `cch` never stores or transmits your tokens.

**Why not pass the account's token to `claude` directly?** Refreshing an OAuth login revokes the previous access token immediately. A `claude` started with a fixed token cannot pick up the new one, so any refresh of that account, by another chat or another tool, would interrupt the conversation with a login prompt.

Usage is read through the Claude Code control protocol (`get_usage`), which costs no tokens.

### Files

| Path | Contents |
| --- | --- |
| `~/.config/cch/accounts.json` | Account registry (numbers, names, directories) |
| `~/.local/share/cch/accounts/N/` | Login of each account created with `cch add` |
| `~/.cache/cch/usage.json` | Last usage read, used by shell completions |
| `<claude config dir>/.cch-account` | Default account for that Claude config dir |

## Platform support

| Platform | Status |
| --- | --- |
| Linux (x86_64, arm64) | Supported |
| macOS (Intel, Apple Silicon) | Supported. Claude Code keeps logins in the macOS Keychain and `cch` reads them from there |
| Windows | Not supported |

## Limitations

- Switching accounts happens between chats: exit the current chat, then run `cch N -c`. A running chat cannot change accounts.
- An account shares its conversations with the Claude config dir `cch` was last run from. Using the same account from two different Claude config dirs at the same time sends both conversations to the most recent one.
- `Ctrl+C` is handled by `claude`; `cch` does not intercept it.

## Terms of use

Using several subscription accounts may be subject to Anthropic's terms of service. You are responsible for making sure your use complies with them. This project is not affiliated with, endorsed by, or sponsored by Anthropic.

## License

[MIT](LICENSE)
