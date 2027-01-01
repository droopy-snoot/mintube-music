<div align="center">

<img src="assets/mintube.png" alt="MinTube Music logo" width="84" height="84" />

# MinTube Music

**A standalone, pure-Rust YouTube Music player for desktop and [Android](#android).**

[![Release](https://img.shields.io/github/v/release/droopy-snoot/mintube-music?color=2DD4BF&label=release&style=flat-square)](https://github.com/droopy-snoot/mintube-music/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-100%25%20native-F74C00?logo=rust&logoColor=white&style=flat-square)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Windows%2011%20%7C%20Linux-x86__64-2DD4BF?style=flat-square)](https://github.com/droopy-snoot/mintube-music/releases)
[![Zero Bloat](https://img.shields.io/badge/1.9%20MB-zero%20yt--dlp%20%7C%20zero%20WebView-6EE7B7?style=flat-square)](#why-mintube-music)
[![License: MIT](https://img.shields.io/badge/License-MIT-A49DAD.svg?style=flat-square)](LICENSE)

<br />

[Features](#features) &nbsp;·&nbsp; [Screenshots](#screenshots) &nbsp;·&nbsp; [Install](#install) &nbsp;·&nbsp; [Sign-In Guide](#sign-in-guide) &nbsp;·&nbsp; [Controls](#controls) &nbsp;·&nbsp; [Build](#build-from-source) &nbsp;·&nbsp; [Security](SECURITY.md)

<br />

<img src="assets/screenshots/hero-showcase.png" alt="MinTube Music 3D parallax showcase" width="100%" />

*No Electron. No WebView. No `yt-dlp`. No Python. No Node. No Deno. 100% Free & Open Source.*

</div>

---

## Why MinTube Music?

| Metric | Electron / Web | MinTube Music `v1.3.0` | Android `v1.2.0` |
| --- | --- | --- | --- |
| **Binary size** | `150–300+ MB` | **`1.9 MB`** (Windows) · **`2.5 MB`** (Linux) | **`2.4 MB`** APK covering three CPU types |
| **Memory** | `250–500 MB` | **`~15 MB`** private RAM | **`~22 MB`** private RAM playing with the screen off · **`~40 MB`** on screen |
| **Cold track resolve** | `1–5 s` (Python / `yt-dlp`) | **`479 ms`** median Linux (`423–716 ms`, HLS ADTS) · **`287 ms`** Windows | **`693 ms`** median (`632–1175 ms`) |
| **External runtimes** | Chromium / Python / Node | **None** — uses OS-native APIs directly | **None** — system media player, codecs, and TLS; no Java or Kotlin code |
| **Album art** | Browser GPU compositor | **Lossless Kitty Graphics** (`kitty`/`ghostty`) + **RLE Sixel** (Windows Terminal/`foot`/`wezterm`) | System image views, drawn by the phone's GPU |
| **Audio buffer** | Unbounded growth | **Sliding HTTP `Range` window** (`512 KB` back / `1 MB` ahead) | **Whole song saved to disk in one burst**, then the network rests (`256 MB` cache) |

<sub>Android figures come from an Android 15 x86-64 emulator, not a phone, using a build made shortly before `v1.1.0`; the sizes are from the current versions, and the other desktop figures from `v1.2.1` or earlier. Resolve is the time to look up a song and receive its first `16 KB`, over 21 songs.</sub>

---

## Features

- **Direct InnerTube streaming** — pure-Rust `VISIONOS` + `WEB_REMIX` resolver with persistent URL caching, `visitorData`, and automatic client health cooldowns. Zero `yt-dlp`.
- **OS-native HTTP/TLS & image decoding** — `winhttp.dll` + WIC on Windows; keep-alive pooled `libcurl` + `gdk-pixbuf-2.0` on Linux. Zero bundled TLS stacks or image crates.
- **Bounded-RAM Range audio engine** — chunked HTTP `Range` streaming (`64 KB` first → `256 KB` next) into `symphonia` (`isomp4` + `aac`) + `cpal`, with live 3-band EQ, 16-bar waveform, gapless queue prefetch, generation-guarded `Range` seeks, and Bluetooth multipoint hot-swap.
- **Pixel-sharp album art & thumbnails** — auto-detects **Kitty Graphics Protocol** (lossless 32-bit RGBA) on `kitty`/`ghostty` and falls back to **pure-Rust median-cut + Floyd-Steinberg RLE Sixel** on Windows Terminal `1.22+`, `foot`, and `wezterm`.
- **Synced lyrics (`LRCLIB`)** — timestamped LRC highlighting with `+250 ms` anticipation, smooth auto-scroll (yields to manual scroll), exact click-to-seek, and fallback to YouTube Music lyrics.
- **One-click `⚷` Sign-In Modal (Zero WebView)** — no terminal commands needed! Click the tiny `⚷` key in the bottom-left corner for a guided in-app sign-in card with automatic private browser launch, clipboard paste & auto-clear, live `RotateCookies` / `music.youtube.com` credential rotation, and YouTube Premium status detection.
- **Native desktop chrome & media keys** — borderless dark `#131115` window with slim Win32/DWM grabber bar + Windows SMTC on Windows, and auto-detected borderless terminal + DBus MPRIS on Linux.
- **Offline downloads** — press `d` on any track to save `.m4a` to `~/Music/mintube/`.

---

## Screenshots

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/screenshots/now-playing.png" alt="Now Playing with album art and synced LRCLIB lyrics" /><br />
      <sub><b>Now Playing</b> — Lossless album cover, 20 thumbnails, <code>378 ms</code> resolve, <code>Lyrics · SYNC</code></sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/screenshots/player.png" alt="Search results and library sidebar" /><br />
      <sub><b>Search &amp; Browse</b> — Instant results, sidebar nav, tiny <code>⚷</code> sign-in key at bottom-left</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="assets/screenshots/signin-modal.png" alt="In-app guided Sign-In modal" width="76%" /><br />
      <sub><b>Built-in Sign-In Modal</b> — Click the little <code>⚷</code> key (or press <code>K</code>) to unlock Home, Playlists, Liked &amp; YouTube Premium</sub>
    </td>
  </tr>
</table>

---

## Install

### Linux / Unix (one-liner)

```sh
curl -fsSL https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.sh | sh
```

Supports `--method auto|release|source`, `--version v1.3.0`, `--dry-run`, and `--uninstall`.  
**Runtime libraries:** `libcurl`, `gdk-pixbuf-2.0`, `libasound2` (ALSA), `libdbus-1` (MPRIS), plus a graphics terminal (`kitty`, `ghostty`, `foot`, or `wezterm`).

### Windows (PowerShell one-liner)

```powershell
irm https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.ps1 | iex
```

Automatically picks **Scoop** → **WinGet** → **Chocolatey** → **SHA-256 verified GitHub Release setup `.exe`**.  
Supports `-Method auto|winget|scoop|choco|release`, `-Version v1.3.0`, `-DryRun`, and `-Uninstall`.  
**Requirements:** Windows 11 with [Windows Terminal](https://github.com/microsoft/terminal) (`wt.exe` 1.22+ for Sixel). Zero external runtimes needed.

### Direct Downloads & Package Managers

| Platform | Method |
| --- | --- |
| **Windows Installer** | [`mintube-music-v1.3.0-x86_64-windows-setup.exe`](https://github.com/droopy-snoot/mintube-music/releases/latest) (per-user, no admin) |
| **Windows Portable** | [`mintube-music-v1.3.0-x86_64-windows.zip`](https://github.com/droopy-snoot/mintube-music/releases/latest) → run `.\install.ps1` |
| **Scoop** | `scoop install https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/packaging/scoop/mintube-music.json` |
| **Chocolatey** | `choco install mintube-music` (`packaging/chocolatey/`) |
| **WinGet** | `packaging/winget/droopy-snoot.MinTubeMusic.yaml` |
| **Linux `.tar.gz`** | [`mintube-music-v1.3.0-x86_64-linux.tar.gz`](https://github.com/droopy-snoot/mintube-music/releases/latest) → run `./install.sh` |

Every release includes `SHA256SUMS.txt` for integrity verification.

---

<a id="sign-in-guide"></a>

## Sign-In Guide (Click the Tiny `⚷` Key)

Guest search works right away with no account. To unlock **Home, Playlists, Liked, Albums, followed Artists, and YouTube Premium**:

1. **Click the little `⚷` key** in the bottom-left corner next to `● Guest` (or press **`K`**).
2. Click **`[1] ↗ Browser`** — opens a clean **Private / Incognito** window at `music.youtube.com` (automatically falls back to another browser if your default fails to launch). Sign in normally.
3. Press **`F12`** to open DevTools, click **`Network`**, filter by **`HTML`** (or **`Doc`** in Chrome/Edge), press **`F5`** to reload, click the **`music.youtube.com`** row (`200`), open **`Headers`** → scroll to **`Request Headers`**, and right-click **`Cookie`** → **`Copy Value`**:

<div align="center">
  <img src="assets/screenshots/f12-guide.png" alt="Real Firefox Private Window DevTools screenshot annotated with steps 1-4 to copy the Cookie header" width="96%" />
</div>

4. **Close the private window *without* signing out** (so your browser doesn't conflict with background cookie rotation).
5. Back in MinTube Music, click **`[2] Paste & Sign In`** — it validates `SAPISID=`, saves securely (`0600`), **clears your clipboard immediately**, verifies your account & Premium status, and loads **Home**!

> [!CAUTION]
> **Never share, screenshot, or commit your `Cookie` value or `cookies.txt`.** MinTube Music never logs secret cookie values and automatically clears your clipboard after saving.

---

## Controls

| Key / Mouse | Action | Key / Mouse | Action |
| --- | --- | --- | --- |
| `K` / Click **`⚷`** | Open Sign-In / Account modal | `Space` / Click **`▶`** | Play / Pause |
| `1`–`8` / `Tab` | Switch source | `n` / `p` / Click **`▸▸`** **`◂◂`** | Next / Previous track |
| `j` / `k` / `↑` / `↓` | Move selection | `f` / `b` | Seek `+5s` / `-5s` |
| `g` / `G` / `PgUp` / `PgDn` / Scroll bar | Top / Bottom / By page / Jump | `+` / `-` / `m` | Volume up / down / mute |
| `Enter` / `l` / Click | Play / Open | `s` / `r` / Click **`⇄`** **`↻`** | Shuffle / Repeat (`Off`/`All`/`One`) |
| `Esc` / `h` | Clear filter, then back | `a` / `e` / `C` | Queue / Play next / Clear queue |
| `S` / `/` | Search / Filter | `d` | Save offline (`.m4a`) |
| `y` / `u` | Toggle panel / Lyrics ↔ Up Next | Click lyric / bar | Exact seek |
| `[` / `]` / Wheel | Scroll lyrics | Click / Hover + Scroll | Volume slider |
| `?` / `q` | Help / Quit | `F` / Click **`♡`** | Like / unlike the playing song |
| `P` / Click **Play all** | Play the open list, Liked or Downloads | `R` / Click **Shuffle all** | Shuffle and play it |
| `x` / `C` | Remove one / all recent searches | `↑` / `↓` + `Enter` / Click | Run a recent search |
| `t` / Click **`☾`** | Sleep timer: `15`/`30`/`45`/`60` min, end of song, off | `,` | Settings: language, clear cached songs |

---

## Android

The same engine in a native phone app: **about 2 MB** covering three CPU architectures, Android 8.0+, no Java, Kotlin, or Gradle.

- **Sleeps while it plays** — a song is fetched in one burst, then Android's media service plays it from disk. In a 20-second emulator sample with the screen off, the app's process used no measurable CPU time and was never scheduled.
- **Gapless** — the next song is fetched while the radio is still awake and handed to the system in advance.
- **Native** — system widgets, codecs, and TLS over JNI; pure black UI; lock screen, headset, and Bluetooth controls.
- **Complete** — search, Home, library, song radio, queue, synced lyrics, and offline songs, in English and Portuguese.
- **Private** — only network and background-playback permissions; no ads, analytics, or trackers.

Signing in is optional. It opens Google's page in the system WebView, which is destroyed once you are signed in; the session stays in the app's private storage.

<details>
<summary><b>Build the APK</b></summary>

Needs [rustup](https://rustup.rs), the Android SDK (`platforms;android-35`, `build-tools;35.0.0`), and an NDK. `ANDROID_HOME` defaults to `~/Android/Sdk`.

```sh
cd android/apk
cargo run --release --locked                   # unsigned, all ABIs
cargo run --release --locked -- --sign-debug   # installable test build (needs a JDK for apksigner)
adb install -r ../target/mintube-music.apk
```

Android requires a few `Activity`/`Service` subclasses to exist as bytecode. The builder writes that 4.6 KB `classes.dex` directly from [`android/src/classes.rs`](android/src/classes.rs); every method in it is a `native` stub implemented in Rust. The F-Droid recipe lives in [`packaging/fdroid/`](packaging/fdroid/) and the store listing in `fastlane/`.

</details>

---

## Architecture

```mermaid
flowchart LR
    U["mintube-music<br/>(Borderless Dark Launcher)"] --> C["mintube-core<br/>(Pure-Rust TUI + Engine)"]
    C --> HTTP["OS HTTP/TLS<br/>winhttp.dll / libcurl"]
    C --> IMG["OS Image Decode<br/>WIC / gdk-pixbuf-2.0"]
    IMG --> GFX["Lossless Kitty Graphics<br/>&amp; RLE Sixel Art"]
    HTTP --> IT["InnerTube + Auth<br/>SAPISID{,1P,3P}HASH"]
    HTTP --> LRC["LRCLIB<br/>Synced LRC Lyrics"]
    HTTP --> BUF["Sliding Range Buffer<br/>512 KB back / 1 MB ahead"]
    BUF --> AUD["symphonia + cpal<br/>AAC + EQ + Hot-swap"]
    C --> MC["SMTC / MPRIS<br/>(souvlaki)"]
```

<details>
<summary><b>CLI Subcommands (Optional)</b></summary>

```sh
mintube-music                # Launch borderless dark window running mintube-core
mintube-music --print-cmd    # (Linux) Preview detected terminal command
mintube-core                 # Launch TUI directly in current terminal
mintube-core bench [query]   # Benchmark live InnerTube + HTTP Range latency
mintube-core resolve <id>    # Print resolved stream metadata
mintube-core play <id>       # Headless single-track playback
mintube-core login           # Terminal sign-in alternative
mintube-core auth-status     # Check live session & YouTube Premium status
mintube-core refresh         # Rotate & persist session cookies
mintube-core logout          # Remove saved cookies
```

</details>

---

## Build from Source

<details>
<summary><b>Linux (Debian / Ubuntu / Arch / Fedora)</b></summary>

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

</details>

<details>
<summary><b>Windows (MSVC)</b></summary>

```powershell
cargo test --locked
cargo build --release --locked
cargo test --locked --manifest-path mintube-core\Cargo.toml
cargo build --release --locked --manifest-path mintube-core\Cargo.toml
.\scripts\package.ps1
```

</details>

---

## Uninstall

- **Linux:** `./scripts/get.sh --uninstall` (or `./scripts/uninstall.sh`)
- **Windows:** `.\scripts\get.ps1 -Uninstall` (or **Settings → Apps → MinTube Music**)

---

## License & Security

Released under the [MIT License](LICENSE). Some Android icons come from [Material Icons](https://github.com/google/material-design-icons) (Apache-2.0). Not affiliated with YouTube or Google. See [SECURITY.md](SECURITY.md) for the security model, `cookies.txt` protection, and responsible disclosure.
