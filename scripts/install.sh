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
if [[ -n "${XDG_CONFIG_HOME:-}" && "${XDG_CONFIG_HOME}" != /* ]]; then
  echo "Error: XDG_CONFIG_HOME must be an absolute path." >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

BIN_DIR="${HOME}/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/mintube-music"
ICON_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor/256x256/apps"
APP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"

for target_dir in "${BIN_DIR}" "${DATA_DIR}" "${ICON_DIR}" "${APP_DIR}"; do
  if [[ -L "${target_dir}" ]]; then
    echo "Error: refusing to install through symlink directory: ${target_dir}" >&2
    exit 1
  fi
done

mkdir -p "${BIN_DIR}" "${DATA_DIR}" "${ICON_DIR}" "${APP_DIR}"

if [[ -f "${SCRIPT_DIR}/mintube-music" ]]; then
  SRC_RUNNER="${SCRIPT_DIR}/mintube-music"
  SRC_CORE="${SCRIPT_DIR}/mintube-core"
  SRC_ICON="${SCRIPT_DIR}/mintube.png"
  SRC_DESKTOP="${SCRIPT_DIR}/mintube-music.desktop"
else
  SRC_RUNNER="${ROOT_DIR}/target/release/mintube-music"
  SRC_CORE="${ROOT_DIR}/mintube-core/target/release/mintube-core"
  SRC_ICON="${ROOT_DIR}/assets/mintube.png"
  SRC_DESKTOP="${ROOT_DIR}/packaging/linux/mintube-music.desktop"
fi

if [[ ! -f "${SRC_RUNNER}" || -L "${SRC_RUNNER}" ]]; then
  echo "Error: mintube-music binary not found or unsafe at ${SRC_RUNNER}" >&2
  exit 1
fi
if [[ ! -f "${SRC_CORE}" || -L "${SRC_CORE}" ]]; then
  echo "Error: mintube-core binary not found or unsafe at ${SRC_CORE}" >&2
  exit 1
fi

for target_file in \
  "${BIN_DIR}/mintube-music" \
  "${BIN_DIR}/mintube-core" \
  "${DATA_DIR}/mintube-core" \
  "${ICON_DIR}/mintube-music.png" \
  "${APP_DIR}/mintube-music.desktop"; do
  if [[ -L "${target_file}" ]]; then
    echo "Error: refusing to overwrite symlink target: ${target_file}" >&2
    exit 1
  fi
done

install -m 755 "${SRC_RUNNER}" "${BIN_DIR}/mintube-music"
install -m 755 "${SRC_CORE}" "${DATA_DIR}/mintube-core"
install -m 755 "${SRC_CORE}" "${BIN_DIR}/mintube-core"

if [[ -f "${SRC_ICON}" && ! -L "${SRC_ICON}" ]]; then
  install -m 644 "${SRC_ICON}" "${ICON_DIR}/mintube-music.png"
  command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor" >/dev/null 2>&1 || true
fi

# Install KDE Konsole borderless dark profile + matching #131115 KWin titlebar theme when KDE/Konsole is present.
if command -v konsole >/dev/null 2>&1 || command -v kwriteconfig6 >/dev/null 2>&1; then
  DATA_BASE="${XDG_DATA_HOME:-${HOME}/.local/share}"
  KONSOLE_DIR="${DATA_BASE}/konsole"
  SCHEME_DIR="${DATA_BASE}/color-schemes"
  if [[ ! -L "${KONSOLE_DIR}" ]]; then
    mkdir -p "${KONSOLE_DIR}"
    if [[ ! -L "${KONSOLE_DIR}/MinTubeMusic.colorscheme" ]]; then
      cat > "${KONSOLE_DIR}/MinTubeMusic.colorscheme" <<'EOF'
[Background]
Color=19,17,21

[BackgroundFaint]
Color=19,17,21

[BackgroundIntense]
Color=28,25,31

[Foreground]
Color=242,240,245

[ForegroundFaint]
Color=164,157,173

[ForegroundIntense]
Color=255,255,255

[General]
Blur=false
ColorRandomization=false
Description=MinTube Music
Opacity=1
EOF
    fi
    if [[ ! -L "${KONSOLE_DIR}/MinTubeMusic.profile" ]]; then
      cat > "${KONSOLE_DIR}/MinTubeMusic.profile" <<'EOF'
[Appearance]
ColorScheme=MinTubeMusic

[General]
Icon=mintube-music
LocalTabTitleFormat=MinTube Music
Name=MinTubeMusic
ShowTerminalSizeHint=false
TerminalColumns=136
TerminalRows=36
TerminalMargin=0

[Scrolling]
HistoryMode=0
ScrollBarPosition=2

[Terminal Features]
BlinkingCursorEnabled=false
EOF
    fi
  fi

  if [[ ! -L "${SCHEME_DIR}" ]]; then
    mkdir -p "${SCHEME_DIR}"
    if [[ ! -L "${SCHEME_DIR}/MinTubeMusic.colors" ]]; then
      cat > "${SCHEME_DIR}/MinTubeMusic.colors" <<'EOF'
[General]
Name=MinTubeMusic

[WM]
activeBackground=19,17,21
activeBlend=19,17,21
activeForeground=164,157,173
inactiveBackground=19,17,21
inactiveBlend=19,17,21
inactiveForeground=109,103,118
EOF
    fi
  fi

  # Register a scoped KWin 6 window rule matching ONLY the MinTube Music Konsole window
  # (by wmclass=konsole + title substring "MinTube Music") so Plasma's taskbar shows the
  # MinTube Music icon (desktopfile=mintube-music) and uses the #131115 dark titlebar.
  if command -v kwriteconfig6 >/dev/null 2>&1; then
    KWIN_RULE_ID="7d4e2a10-9c3b-4f8a-b6e1-0a2b3c4d5e6f"
    KWIN_RC="${XDG_CONFIG_HOME:-${HOME}/.config}/kwinrulesrc"
    if [[ ! -L "${KWIN_RC}" ]]; then
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key Description "MinTube Music KDE Integration"
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key wmclass "konsole"
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key wmclasscomplete false
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key wmclassmatch 2
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key title "MinTube Music"
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key titlematch 2
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key desktopfile "mintube-music"
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key desktopfilerule 2
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key decocolor "MinTubeMusic"
      kwriteconfig6 --file kwinrulesrc --group "${KWIN_RULE_ID}" --key decocolorrule 2
      CUR_ORDER=""
      if [[ -f "${KWIN_RC}" ]]; then
        CUR_ORDER="$(awk -F= '/^Order=/{print $2; exit}' "${KWIN_RC}" 2>/dev/null || true)"
      fi
      case ",${CUR_ORDER}," in
        *",${KWIN_RULE_ID},"*) ;;
        *)
          if [[ -n "${CUR_ORDER}" ]]; then
            NEW_ORDER="${CUR_ORDER},${KWIN_RULE_ID}"
          else
            NEW_ORDER="${KWIN_RULE_ID}"
          fi
          kwriteconfig6 --file kwinrulesrc --group General --key Order "${NEW_ORDER}"
          ;;
      esac
      command -v dbus-send >/dev/null 2>&1 && dbus-send --session --type=method_call --dest=org.kde.KWin /KWin org.kde.KWin.reconfigure >/dev/null 2>&1 || true
    fi
  fi
fi

if [[ -f "${SRC_DESKTOP}" && ! -L "${SRC_DESKTOP}" ]]; then
  EXEC_BIN="${BIN_DIR}/mintube-music"
  if [[ "${EXEC_BIN}" == *[[:space:]\"\'\\]* ]]; then
    ESCAPED_BIN="${EXEC_BIN//\\/\\\\}"
    ESCAPED_BIN="${ESCAPED_BIN//\"/\\\"}"
    ESCAPED_BIN="${ESCAPED_BIN//\$/\\\$}"
    ESCAPED_BIN="${ESCAPED_BIN//\`/\\\`}"
    EXEC_LINE="Exec=\"${ESCAPED_BIN}\""
  else
    EXEC_LINE="Exec=${EXEC_BIN}"
  fi
  ICON_LINE="Icon=${ICON_DIR}/mintube-music.png"
  TMP_DESKTOP="$(mktemp "${APP_DIR}/.mintube-music.desktop.XXXXXX")"
  trap 'rm -f "${TMP_DESKTOP:-}"' EXIT
  EXEC_LINE="${EXEC_LINE}" ICON_LINE="${ICON_LINE}" awk '{ if ($0 == "Exec=mintube-music") print ENVIRON["EXEC_LINE"]; else if ($0 == "Icon=mintube-music") print ENVIRON["ICON_LINE"]; else print }' "${SRC_DESKTOP}" > "${TMP_DESKTOP}"
  chmod 644 "${TMP_DESKTOP}"
  mv -f "${TMP_DESKTOP}" "${APP_DIR}/mintube-music.desktop"
  trap - EXIT
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
  if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 >/dev/null 2>&1 || true
  elif command -v kbuildsycoca5 >/dev/null 2>&1; then
    kbuildsycoca5 >/dev/null 2>&1 || true
  fi
fi

echo "Installed MinTube Music to ${BIN_DIR}/mintube-music"
echo "Installed mintube-core to ${BIN_DIR}/mintube-core"
echo "Desktop entry: ${APP_DIR}/mintube-music.desktop"
