#!/bin/sh
# cch installer.
#   curl -fsSL https://raw.githubusercontent.com/campos2504/cch/main/install.sh | sh
#   ./install.sh --from-source     (inside a local clone)
# Env: CCH_INSTALL_DIR (default ~/.local/bin)
set -eu

REPO="campos2504/cch"
INSTALL_DIR="${CCH_INSTALL_DIR:-$HOME/.local/bin}"
FROM_SOURCE=0

for arg in "$@"; do
  case "$arg" in
    --from-source) FROM_SOURCE=1 ;;
    -h|--help)
      echo "Usage: install.sh [--from-source]"
      echo "Installs cch into \$CCH_INSTALL_DIR (default ~/.local/bin) and shell completions."
      exit 0 ;;
    *) echo "cch: unknown option: $arg" >&2; exit 2 ;;
  esac
done

say() { printf 'cch: %s\n' "$*"; }
err() { printf 'cch: error: %s\n' "$*" >&2; }
have() { command -v "$1" >/dev/null 2>&1; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT INT TERM

detect_target() {
  os="$(uname -s)"; arch="$(uname -m)"
  case "$os" in
    Linux)
      case "$arch" in
        x86_64|amd64) echo x86_64-unknown-linux-gnu ;;
        aarch64|arm64) echo aarch64-unknown-linux-gnu ;;
        *) return 1 ;;
      esac ;;
    Darwin)
      case "$arch" in
        x86_64) echo x86_64-apple-darwin ;;
        arm64|aarch64) echo aarch64-apple-darwin ;;
        *) return 1 ;;
      esac ;;
    *) return 1 ;;
  esac
}

fetch() { # url dest
  if have curl; then curl -fsSL "$1" -o "$2"
  elif have wget; then wget -qO "$2" "$1"
  else return 1; fi
}

mkdir -p "$INSTALL_DIR"

install_release() {
  target="$(detect_target)" || { say "no prebuilt binary for $(uname -s)/$(uname -m)"; return 1; }
  url="https://github.com/$REPO/releases/latest/download/cch-$target.tar.gz"
  say "downloading $url"
  fetch "$url" "$TMP/cch.tar.gz" || { say "download failed"; return 1; }
  tar -xzf "$TMP/cch.tar.gz" -C "$TMP" cch || { say "bad archive"; return 1; }
  install -m 755 "$TMP/cch" "$INSTALL_DIR/cch"
}

install_cargo_git() {
  have cargo || { err "cargo not found; install Rust (https://rustup.rs) or use a release binary"; return 1; }
  say "building from source with cargo (this may take a minute)"
  cargo install --git "https://github.com/$REPO" --root "$TMP/root" --force
  install -m 755 "$TMP/root/bin/cch" "$INSTALL_DIR/cch"
}

install_local() {
  have cargo || { err "cargo not found; install Rust (https://rustup.rs)"; return 1; }
  [ -f Cargo.toml ] || { err "run --from-source inside the cch repository"; return 1; }
  say "building with cargo build --release"
  cargo build --release
  install -m 755 target/release/cch "$INSTALL_DIR/cch"
}

if [ "$FROM_SOURCE" = 1 ]; then
  install_local || exit 1
else
  install_release || install_cargo_git || exit 1
fi
say "installed $INSTALL_DIR/cch"

# Completions
CCH="$INSTALL_DIR/cch"
comp() { # shell dest
  mkdir -p "$(dirname "$2")"
  if "$CCH" completion "$1" > "$TMP/comp.$1" 2>/dev/null && [ -s "$TMP/comp.$1" ]; then
    cp "$TMP/comp.$1" "$2"
    say "$1 completion -> $2"
  else
    say "could not generate $1 completion (skipped)"
  fi
}

if have fish; then comp fish "$HOME/.config/fish/completions/cch.fish"; fi
if have bash; then comp bash "$HOME/.local/share/bash-completion/completions/cch"; fi
if have zsh; then
  comp zsh "$HOME/.zfunc/_cch"
  if ! grep -qs '\.zfunc' "$HOME/.zshrc" 2>/dev/null; then
    say "zsh: add this to ~/.zshrc (before compinit):"
    echo '  fpath+=~/.zfunc; autoload -U compinit && compinit'
  fi
fi

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) say "warning: $INSTALL_DIR is not in your PATH; add it, e.g.  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac

say "done. Try: cch add 2   then   cch"
