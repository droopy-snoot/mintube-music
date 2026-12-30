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
  TMP_DESKTOP="$(mktemp "${APP_DIR}/.mintube-music.desktop.XXXXXX")"
  trap 'rm -f "${TMP_DESKTOP:-}"' EXIT
  EXEC_LINE="${EXEC_LINE}" awk '{ if ($0 == "Exec=mintube-music") print ENVIRON["EXEC_LINE"]; else print }' "${SRC_DESKTOP}" > "${TMP_DESKTOP}"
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
