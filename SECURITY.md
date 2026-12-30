# Security Policy

## Scope & Architecture

MinTube Music consists of two pure-Rust components:
- **`mintube-music`** — lightweight native launcher and borderless dark window chrome wrapper (zero network access in the launcher itself).
- **`mintube-core`** — standalone zero-`yt-dlp`, zero-Python, zero-WebView YouTube Music TUI player using OS-native HTTP/TLS (`winhttp.dll` on Windows, system `libcurl` on Linux) and OS-native image decoding (WIC on Windows, `gdk-pixbuf-2.0` on Linux).

Security design principles:
- **Zero embedded browser / WebView** — initial sign-in opens the user's normal private/incognito browser with no debugging flags; subsequent rotation uses direct HTTPS `RotateCookies` calls via OS TLS.
- **No elevated privileges** — installers and runtime operate strictly per-user (`PrivilegesRequired=lowest`, `~/.local`).
- **Hardened execution** — Windows runner locks DLL search order to `System32`, spawns resolved absolute paths via `CreateProcessW` (no shell execution), validates executable paths against argument/command delimiters, and verifies target window class + PID before every window operation. Linux runner ignores relative/empty `PATH` entries, requires executable file bits, and executes validated absolute paths.
- **Supply-chain verification** — release CI runs with least-privilege tokens, SHA-pinned GitHub Actions, `--locked` Cargo builds, and `SHA256SUMS.txt` verification inside `scripts/get.sh` and `scripts/get.ps1`.
- **Network scope (`mintube-core`)** — connects only over HTTPS to `music.youtube.com`, `www.youtube.com`, `*.googlevideo.com`, `*.ytimg.com`/`*.googleusercontent.com`, `accounts.google.com/RotateCookies` (only when signed in), and `lrclib.net` (synced lyrics lookup).

## Protecting Your `cookies.txt`

If you opt into signed-in YouTube Music mode in `ytm-tui`:
- Never commit, share, or upload your `cookies.txt` file (it contains live Google session cookies such as `SAPISID`).
- On Linux, `install.sh` restricts `~/.config/ytm-tui` to mode `0700`; keep `cookies.txt` at mode `0600`.
- On Windows, `%APPDATA%\ytm-tui\config\cookies.txt` inherits user-private NTFS permissions.

## Verifying Releases

Every GitHub Release includes a `SHA256SUMS.txt` file covering all `.exe`, `.zip`, and `.tar.gz` artifacts. Always verify checksums before running downloaded installers.

## Reporting a Vulnerability

Please report security issues privately using **GitHub Security Advisories** on this repository (`Security` → `Report a vulnerability`) rather than opening a public issue. Include:
- Affected version and OS (Windows / Linux)
- Reproduction steps or proof of concept
- Potential impact
