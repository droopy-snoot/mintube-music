#!/usr/bin/env sh
# MinTube Music unified Unix/Linux installer
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.sh | sh
#   sh scripts/get.sh [--version v1.0.0] [--method auto|release|source] [--uninstall] [--dry-run]
set -eu

REPO="droopy-snoot/mintube-music"
VERSION="latest"
METHOD="auto"
ACTION="install"
DRY_RUN=0

say() { printf '%s\n' "$*"; }
err() { printf 'Error: %s\n' "$*" >&2; exit 1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || err "--version requires a value (e.g. v0.3.0)"
      VERSION="$2"
      shift 2
      ;;
    --method)
      [ $# -ge 2 ] || err "--method requires auto|release|source"
      METHOD="$2"
      shift 2
      ;;
    --uninstall)
      ACTION="uninstall"
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      cat <<'EOF'
MinTube Music unified installer (Linux / Unix)

Options:
  --version <tag>     Release tag (e.g. v1.0.0) or "latest" (default: latest)
  --method <mode>     auto | release | source (default: auto)
  --uninstall         Remove MinTube Music from ~/.local
  --dry-run           Print actions without downloading or modifying files
  -h, --help          Show this help
EOF
      exit 0
      ;;
    *)
      err "Unknown option: $1 (try --help)"
      ;;
  esac
done

[ -n "${HOME:-}" ] || err "HOME is unset."
case "${HOME}" in /*) ;; *) err "HOME must be an absolute path." ;; esac

BIN_DIR="${HOME}/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/mintube-music"
ICON_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor/256x256/apps"
APP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"

run_cmd() {
  if [ "$DRY_RUN" -eq 1 ]; then
    say "[dry-run] $*"
  else
    "$@"
  fi
}

if [ "$ACTION" = "uninstall" ]; then
  say "Uninstalling MinTube Music from ${HOME}/.local ..."
  for p in \
    "${BIN_DIR}/mintube-music" \
    "${BIN_DIR}/mintube-core" \
    "${ICON_DIR}/mintube-music.png" \
    "${APP_DIR}/mintube-music.desktop"; do
    if [ -L "$p" ]; then
      err "Refusing to remove symlink target: $p"
    fi
    [ -e "$p" ] && run_cmd rm -f "$p"
  done
  if [ -d "$DATA_DIR" ] && [ ! -L "$DATA_DIR" ]; then
    run_cmd rm -rf "$DATA_DIR"
  fi
  command -v update-desktop-database >/dev/null 2>&1 && run_cmd update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  say "Done. Saved cookies under ~/.config/ytm-tui were preserved."
  exit 0
fi

OS="$(uname -s)"
ARCH="$(uname -m)"
say "Detected platform: ${OS} / ${ARCH}"

case "$OS" in
  Linux) ;;
  MINGW*|MSYS*|CYGWIN*)
    err "Windows shell detected. Run scripts/get.ps1 in PowerShell instead:
  irm https://raw.githubusercontent.com/${REPO}/main/scripts/get.ps1 | iex"
    ;;
  Darwin)
    say "Note: prebuilt macOS binaries are not published yet; falling back to --method source."
    [ "$METHOD" = "release" ] && err "No prebuilt release tarball for macOS yet."
    METHOD="source"
    ;;
  *)
    err "Unsupported OS: ${OS}"
    ;;
esac

have_cmd() { command -v "$1" >/dev/null 2>&1; }

fetch_url() {
  url="$1"
  out="$2"
  if have_cmd curl; then
    curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$out"
  elif have_cmd wget; then
    wget --https-only --secure-protocol=TLSv1_2 -qO "$out" "$url"
  else
    err "Neither curl nor wget is installed."
  fi
}

fetch_stdout() {
  url="$1"
  if have_cmd curl; then
    curl --proto '=https' --tlsv1.2 -fsSL "$url"
  elif have_cmd wget; then
    wget --https-only --secure-protocol=TLSv1_2 -qO- "$url"
  else
    err "Neither curl nor wget is installed."
  fi
}

resolve_version() {
  if [ "$VERSION" != "latest" ]; then
    case "$VERSION" in
      v[0-9]*.[0-9]*.[0-9]*) printf '%s\n' "$VERSION" ;;
      [0-9]*.[0-9]*.[0-9]*) printf 'v%s\n' "$VERSION" ;;
      *) err "Invalid version tag: ${VERSION}" ;;
    esac
    return
  fi
  api_json="$(fetch_stdout "https://api.github.com/repos/${REPO}/releases/latest")"
  tag="$(printf '%s\n' "$api_json" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  [ -n "$tag" ] || err "Could not determine latest release tag from GitHub."
  printf '%s\n' "$tag"
}

check_sha256() {
  sums_file="$1"
  archive_name="$2"
  archive_path="$3"
  expected="$(awk -v f="$archive_name" '$2 == f || $2 == "*"f { print $1; exit }' "$sums_file")"
  [ -n "$expected" ] || err "No SHA-256 entry found for ${archive_name} in SHA256SUMS.txt"
  if have_cmd sha256sum; then
    actual="$(sha256sum "$archive_path" | awk '{ print $1 }')"
  elif have_cmd shasum; then
    actual="$(shasum -a 256 "$archive_path" | awk '{ print $1 }')"
  else
    err "Neither sha256sum nor shasum is installed; cannot verify download."
  fi
  [ "$actual" = "$expected" ] || err "SHA-256 mismatch for ${archive_name} (expected ${expected}, got ${actual})"
  say "Verified SHA-256 for ${archive_name}"
}

install_from_release() {
  case "$ARCH" in
    x86_64|amd64) ;;
    *) err "No prebuilt Linux release for arch ${ARCH}; use --method source." ;;
  esac

  if [ "$DRY_RUN" -eq 1 ]; then
    say "[dry-run] Would resolve latest release from https://github.com/${REPO}/releases"
    say "[dry-run] Would download archive + SHA256SUMS.txt, verify checksum, and run install.sh"
    return
  fi

  TAG="$(resolve_version)"
  ARCHIVE_NAME="mintube-music-${TAG}-x86_64-linux.tar.gz"
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

  WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/mintube-install.XXXXXX")"
  trap 'rm -rf "$WORK_DIR"' EXIT HUP INT TERM

  say "Downloading ${ARCHIVE_NAME} and SHA256SUMS.txt ..."
  fetch_url "${BASE_URL}/${ARCHIVE_NAME}" "${WORK_DIR}/${ARCHIVE_NAME}"
  fetch_url "${BASE_URL}/SHA256SUMS.txt" "${WORK_DIR}/SHA256SUMS.txt"

  check_sha256 "${WORK_DIR}/SHA256SUMS.txt" "${ARCHIVE_NAME}" "${WORK_DIR}/${ARCHIVE_NAME}"

  mkdir -p "${WORK_DIR}/extract"
  tar --no-same-owner -xzf "${WORK_DIR}/${ARCHIVE_NAME}" -C "${WORK_DIR}/extract"
  INSTALL_SH="$(find "${WORK_DIR}/extract" -maxdepth 2 -name install.sh -type f | head -n 1)"
  [ -n "$INSTALL_SH" ] || err "install.sh not found inside ${ARCHIVE_NAME}."
  sh "$INSTALL_SH"
}

install_from_source() {
  have_cmd cargo || err "Rust/cargo is required for --method source (https://rustup.rs)."
  have_cmd git || err "git is required for --method source."

  if [ "$DRY_RUN" -eq 1 ]; then
    say "[dry-run] Would clone https://github.com/${REPO}.git and build mintube-core + mintube-music"
    return
  fi

  SRC_DIR="$(mktemp -d "${TMPDIR:-/tmp}/mintube-src.XXXXXX")"
  trap 'rm -rf "$SRC_DIR"' EXIT HUP INT TERM
  git clone --depth 1 "https://github.com/${REPO}.git" "${SRC_DIR}/repo"
  if [ -f "${SRC_DIR}/repo/mintube-core/Cargo.toml" ]; then
    say "Building mintube-core ..."
    cargo build --release --locked --manifest-path "${SRC_DIR}/repo/mintube-core/Cargo.toml"
    mkdir -p "$BIN_DIR"
    [ ! -L "${BIN_DIR}/mintube-core" ] || err "Refusing to overwrite symlink ${BIN_DIR}/mintube-core"
    install -m 755 "${SRC_DIR}/repo/mintube-core/target/release/mintube-core" "${BIN_DIR}/mintube-core"
    say "Installed ${BIN_DIR}/mintube-core"
  fi
  say "Building mintube-music ..."
  cargo build --release --locked --manifest-path "${SRC_DIR}/repo/Cargo.toml"
  sh "${SRC_DIR}/repo/scripts/install.sh"
}

case "$METHOD" in
  auto|release)
    install_from_release
    ;;
  source)
    install_from_source
    ;;
  *)
    err "Invalid --method: ${METHOD} (expected auto|release|source)"
    ;;
esac
