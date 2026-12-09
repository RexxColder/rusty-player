#!/usr/bin/env bash
# Instala Rusty Player en el menú de aplicaciones del usuario (Linux).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${1:-$ROOT/target/release/rusty-player}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
BINDIR="$HOME/.local/bin"

if [[ ! -x "$BIN" ]]; then
    echo "No encontré el binario: $BIN" >&2
    echo "Compilá primero: cargo build --release -p rusty-app" >&2
    exit 1
fi

install -Dm755 "$BIN" "$BINDIR/rusty-player"
install -Dm644 "$ROOT/packaging/rusty-player.png" \
    "$DATA/icons/hicolor/256x256/apps/rusty-player.png"
mkdir -p "$DATA/applications"
sed -e "s|^Exec=.*|Exec=$BINDIR/rusty-player|" \
    -e "s|^TryExec=.*|TryExec=$BINDIR/rusty-player|" \
    "$ROOT/packaging/rusty-player.desktop" \
    > "$DATA/applications/rusty-player.desktop"
chmod 644 "$DATA/applications/rusty-player.desktop"

update-desktop-database "$DATA/applications" >/dev/null 2>&1 || true
gtk-update-icon-cache -f -t "$DATA/icons/hicolor" >/dev/null 2>&1 || true
kbuildsycoca6 >/dev/null 2>&1 || true

echo "Instalado: $DATA/applications/rusty-player.desktop"
echo "Binario:   $BINDIR/rusty-player"
