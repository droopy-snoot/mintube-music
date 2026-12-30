<div align="center">

<img src="assets/mintube.png" alt="MinTube Music logo" width="84" height="84" />

# MinTube Music

**A standalone, pure-Rust YouTube Music desktop player.**

[![Release](https://img.shields.io/github/v/release/droopy-snoot/mintube-music?color=2DD4BF&label=release)](https://github.com/droopy-snoot/mintube-music/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-100%25%20native-F74C00?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Windows%2011%20%7C%20Linux-x86__64-2DD4BF)](https://github.com/droopy-snoot/mintube-music/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-6EE7B7.svg)](LICENSE)

*No Electron. No WebView. No `yt-dlp`. No Python. No Node. No Deno.*  
*Just **1.57 MB** on Windows (**2.3 MB** on Linux) of native Rust — OS TLS, OS image decoding, Sixel album art, synced lyrics, and live media controls.*

</div>

---

## Why MinTube Music?

| Metric | Electron / Web | MinTube Music `v1.0.0` |
| --- | --- | --- |
| **Binary size** | `150–300+ MB` | **`1.57 MB`** (Windows) · **`2.3 MB`** (Linux) |
| **RAM** | `250–500 MB` | **`~15 MB`** private RAM |
| **Cold track resolve** | `1–5 s` (Python / `yt-dlp`) | **`205 ms`** median on Linux (`162–602 ms`) · **`287 ms`** on Windows |
| **External runtimes** | Chromium / Python / Node | **None** — uses OS-native APIs directly |
| **Audio buffer** | Unbounded memory growth | **Sliding HTTP `Range` window** (`512 KB` back / `1 MB` ahead) |

## Features

- **Direct InnerTube streaming** — pure-Rust `VISIONOS` + `WEB_REMIX` resolver with persistent URL cache, `visitorData`, and automatic client health cooldowns. Zero `yt-dlp`.
- **OS-native HTTP/TLS & image decoding** — `winhttp.dll` + WIC on Windows; keep-alive pooled `libcurl` + `gdk-pixbuf-2.0` on Linux. Zero bundled TLS stacks or image crates.
- **Bounded-RAM Range audio engine** — chunked HTTP `Range` streaming (`64 KB` first → `256 KB` next) into `symphonia` (`isomp4` + `aac`) + `cpal`, with live 3-band EQ, 16-bar waveform, gapless queue prefetch, instant rewind/skip via generation-guarded `Range` jumps, and Bluetooth multipoint device hot-swap.
- **Full-color Sixel art** — pure-Rust median-cut + Floyd-Steinberg RLE Sixel encoder rendering centered `200×200` hero covers and `20×20` picker miniatures.
- **Synced lyrics (`LRCLIB`)** — timestamped LRC highlighting with `+250 ms` anticipation, smooth auto-scroll (yields to manual scroll), exact click-to-seek, and automatic fallback to YouTube Music lyrics.
- **Zero-WebView sign-in & credential refresh** — opens your normal private/incognito browser (with automatic fallback if a browser fails to launch), signs requests with `SAPISIDHASH` + `SAPISID1PHASH` + `SAPISID3PHASH`, rotates tokens silently via `RotateCookies` / `music.youtube.com` `Set-Cookie`, and checks live account & YouTube Premium status.
- **Native desktop chrome & media keys** — borderless dark `#131115` window with slim Win32/DWM grabber bar + Windows SMTC on Windows, and auto-detected borderless terminal (`kitty`, `ghostty`, `foot`, `wezterm`, `alacritty`, etc.) + DBus MPRIS on Linux.
- **Offline downloads** — press `d` on any track to save `.m4a` to `~/Music/mintube/` for instant offline playback.

## Architecture

```mermaid
flowchart LR
    U["mintube-music<br/>(Borderless Dark Launcher)"] --> C["mintube-core<br/>(Pure-Rust TUI + Engine)"]
    C --> HTTP["OS HTTP/TLS<br/>winhttp.dll / libcurl"]
    C --> IMG["OS Image Decode<br/>WIC / gdk-pixbuf-2.0"]
    IMG --> SIX["Pure-Rust Sixel<br/>200x200 + 20x20 minis"]
    HTTP --> IT["InnerTube + Auth<br/>SAPISID{,1P,3P}HASH"]
    HTTP --> LRC["LRCLIB<br/>Synced LRC Lyrics"]
    HTTP --> BUF["Sliding Range Buffer<br/>512 KB back / 1 MB ahead"]
    BUF --> AUD["symphonia + cpal<br/>AAC + EQ + Hot-swap"]
    C --> MC["SMTC / MPRIS<br/>(souvlaki)"]
```

## Quick Install

### Linux / Unix (one-liner)

```sh
curl -fsSL https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.sh | sh
```

Options: `--method auto|release|source`, `--version v1.0.0`, `--dry-run`, `--uninstall`.

**Runtime libraries on Linux:** `libcurl`, `gdk-pixbuf-2.0`, `libasound2` (ALSA), `libdbus-1` (MPRIS), and a Sixel-capable terminal (`kitty`, `foot`, `wezterm`, `ghostty`).

### Windows (PowerShell one-liner)

```powershell
irm https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.ps1 | iex
```

Automatically picks **Scoop** → **WinGet** → **Chocolatey** → **SHA-256 verified GitHub Release setup `.exe`**.  
Options: `-Method auto|winget|scoop|choco|release`, `-Version v1.0.0`, `-DryRun`, `-Uninstall`.

**Requirements on Windows:** Windows 11 with [Windows Terminal](https://github.com/microsoft/terminal) (`wt.exe` 1.22+ for Sixel). Zero external runtimes needed.

### Package Managers & Releases

| Platform | Method |
| --- | --- |
| **Windows Installer** | Download `mintube-music-v1.0.0-x86_64-windows-setup.exe` from [Releases](https://github.com/droopy-snoot/mintube-music/releases) (per-user, no admin) |
| **Windows Portable** | Extract `mintube-music-v1.0.0-x86_64-windows.zip` and run `.\install.ps1` |
| **Scoop** | `scoop install https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/packaging/scoop/mintube-music.json` |
| **Chocolatey** | `choco install mintube-music` (manifest in `packaging/chocolatey/`) |
| **WinGet** | Manifest in `packaging/winget/droopy-snoot.MinTubeMusic.yaml` |
| **Linux `.tar.gz`** | Extract `mintube-music-v1.0.0-x86_64-linux.tar.gz` and run `./install.sh` |

Verify downloads against `SHA256SUMS.txt` attached to every release.

## Sign In & YouTube Premium

Guest search works immediately without an account. To unlock **Home, Playlists, Fav, Albums, followed Artists, and YouTube Premium status**:

```sh
mintube-core login        # opens incognito/private browser (zero WebView), saves cookies (0600)
mintube-core auth-status  # prints live account & Premium status
mintube-core refresh      # rotates session cookies via RotateCookies / music.youtube.com
mintube-core logout       # removes cookies.txt safely
```

After copying your raw `Cookie:` header value from DevTools (**F12 → Network → reload → Cookie → Copy Value**) and pasting it into `mintube-core login`, **close the private window without signing out** to avoid concurrent cookie rotation conflicts. Never share or commit `cookies.txt`.

## Controls

| Key / Mouse | Action | Key / Mouse | Action |
| --- | --- | --- | --- |
| `1`–`8` / `Tab` | Switch source | `Space` | Play / Pause |
| `j` / `k` / `↑` / `↓` | Move selection | `n` / `p` | Next / Previous track |
| `g` / `G` | Top / Bottom | `f` / `b` | Seek `+5s` / `-5s` |
| `Enter` / `l` / Click | Play / Open | `+` / `-` / `m` | Volume up / down / mute |
| `Esc` / `h` | Back | `s` / `r` | Shuffle / Repeat (`Off`/`All`/`One`) |
| `S` / `/` | Search / Filter | `a` / `e` / `C` | Queue / Play next / Clear queue |
| `y` / `u` | Toggle panel / Lyrics ↔ Up Next | `d` | Save offline (`.m4a`) |
| `[` / `]` / Wheel | Scroll lyrics | Click lyric / bar | Exact seek |
| `?` / `q` | Help / Quit | Hover + Scroll | Volume slider |

## CLI Subcommands

```sh
mintube-music                # Launch borderless dark window running mintube-core
mintube-music --print-cmd    # (Linux) Preview detected terminal launch command
mintube-core                 # Launch TUI directly in the current terminal
mintube-core bench [query]   # Benchmark live InnerTube + HTTP Range latency
mintube-core resolve <id>    # Print resolved direct stream metadata
mintube-core play <id>       # Headless single-track playback
mintube-core login           # Guided zero-WebView sign-in
mintube-core auth-status     # Live session & Premium check
mintube-core refresh         # Rotate & persist session cookies
mintube-core logout          # Remove saved cookies
```

## Build from Source

### Linux

```sh
# Debian/Ubuntu: sudo apt install pkg-config libasound2-dev libdbus-1-dev libcurl4-openssl-dev libgdk-pixbuf-2.0-dev
# Arch:          sudo pacman -S pkgconf alsa-lib dbus curl gdk-pixbuf2
# Fedora:        sudo dnf install pkgconf-pkg-config alsa-lib-devel dbus-devel libcurl-devel gdk-pixbuf2-devel

cargo test --release --locked
cargo build --release --locked
cargo test --release --locked --manifest-path mintube-core/Cargo.toml
cargo build --release --locked --manifest-path mintube-core/Cargo.toml
./scripts/install.sh
```

### Windows (MSVC)

```powershell
cargo test --locked
cargo build --release --locked
cargo test --locked --manifest-path mintube-core\Cargo.toml
cargo build --release --locked --manifest-path mintube-core\Cargo.toml
.\scripts\package.ps1
```

## Project Layout

```text
mintube-music/
├── .github/workflows/release.yml   # Windows & Linux CI builds + SHA256SUMS.txt release
├── assets/                         # mintube.ico & mintube.png
├── mintube-core/                   # Standalone pure-Rust player engine & TUI
│   └── src/
│       ├── audio.rs                # Sliding-window Range HTTP + symphonia + cpal + EQ
│       ├── auth.rs                 # SAPISID{,1P,3P}HASH, Set-Cookie rotation, Premium check
│       ├── bar.rs                  # Native Win32/DWM grabber bar + SMTC hwnd
│       ├── browser_login.rs        # Zero-WebView private browser launcher w/ crash fallback
│       ├── http.rs                 # OS-native HTTP/TLS (winhttp.dll / pooled libcurl)
│       ├── img.rs                  # OS-native image decoder (WIC / gdk-pixbuf-2.0)
│       ├── innertube.rs            # InnerTube resolver, browse, search, LRCLIB synced lyrics
│       ├── main.rs                 # CLI entrypoint
│       ├── sixel.rs                # Pure-Rust median-cut + RLE Sixel encoder
│       └── tui.rs                  # ratatui UI, Sixel blit, lyrics, SMTC/MPRIS
├── packaging/                      # Inno Setup, Scoop, Chocolatey, WinGet, .desktop
├── scripts/                        # get.sh, get.ps1, install/uninstall, package.ps1
└── src/                            # Native borderless launcher (Win32/DWM & Linux terminals)
```

## Uninstall

- **Linux:** `./scripts/get.sh --uninstall` (or `./scripts/uninstall.sh`)
- **Windows:** `.\scripts\get.ps1 -Uninstall` (or **Settings → Apps → MinTube Music**)

## License

Released under the [MIT License](LICENSE). See [SECURITY.md](SECURITY.md) for security model and vulnerability reporting.
