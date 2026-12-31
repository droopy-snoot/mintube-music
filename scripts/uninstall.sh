#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${HOME:-}" || "${HOME}" != /* || ! -d "${HOME}" ]]; then
  echo "Error: HOME is unset or invalid." >&2
  exit 1
fi
if [[ -n "${XDG_DATA_HOME:-}" && "${XDG_DATA_HOME}" != /* ]]; then
  echo "Error: XDG_DATA_HOME must be an absolute path." >&2
  exit 1
fi

DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/mintube-music"

[[ ! -L "${HOME}/.local/bin/mintube-music" ]] && rm -f "${HOME}/.local/bin/mintube-music"
[[ ! -L "${HOME}/.local/bin/mintube-core" ]] && rm -f "${HOME}/.local/bin/mintube-core"
if [[ ! -L "${DATA_DIR}" ]]; then
  [[ ! -L "${DATA_DIR}/mintube-core" ]] && rm -f "${DATA_DIR}/mintube-core"
  rmdir "${DATA_DIR}" 2>/dev/null || true
fi
[[ ! -L "${HOME}/.local/share/icons/hicolor/256x256/apps/mintube-music.png" ]] && rm -f "${HOME}/.local/share/icons/hicolor/256x256/apps/mintube-music.png"
[[ ! -L "${HOME}/.local/share/applications/mintube-music.desktop" ]] && rm -f "${HOME}/.local/share/applications/mintube-music.desktop"
[[ ! -L "${HOME}/.local/share/konsole/MinTubeMusic.profile" ]] && rm -f "${HOME}/.local/share/konsole/MinTubeMusic.profile"
[[ ! -L "${HOME}/.local/share/konsole/MinTubeMusic.colorscheme" ]] && rm -f "${HOME}/.local/share/konsole/MinTubeMusic.colorscheme"
[[ ! -L "${HOME}/.local/share/color-schemes/MinTubeMusic.colors" ]] && rm -f "${HOME}/.local/share/color-schemes/MinTubeMusic.colors"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "${HOME}/.local/share/applications" >/dev/null 2>&1 || true

echo "Removed MinTube Music binaries, icon, and desktop entry."
echo "Note: saved cookies under ${XDG_CONFIG_HOME:-${HOME}/.config}/ytm-tui were preserved."
