# Backlog

One list for the Android app and what it shares with the desktop. Every item has to respect the
rules that make this app worth using: pure Rust, tiny, no background work, no trackers.

Size: **S** an hour or so · **M** a session · **L** several sessions. Order inside a section is priority.

## Before publishing on F-Droid

- [x] **Search as you type.** Suggestions with playable songs after each short pause; the full song search is added underneath when typing stops.
- [x] **Switch profile.** Account button lists every channel of the account, with a tick on the active one.
- [x] **Session expiry.** Long-lived logins must refresh themselves; when they cannot, say so and offer to sign in again instead of "Could not load". (M)
- [x] **Restore the queue** after the system kills the app: song, position, shuffle and repeat. (S)
- [x] **Test matrix.** Android 8, 10, 13 and 17 (16 KB pages) on emulators; Bluetooth earbuds, sudden disconnect and a phone call on a real phone. Signing in needs a reasonably recent Android System WebView: Google's page stays half empty on version 74 (2019).
- [ ] **One-hour battery run** on a real phone, compared with the official app. Publish the numbers, whatever they are. (S)
- [x] **Segmented (HLS) fallback** when YouTube refuses the direct file after the first megabyte, as already seen on desktop. (M)

## Next

- [x] **Like / unlike** from the player and the notification. (S)
- [x] **Page title and "Play all / Shuffle"** at the top of an open playlist, album or artist. (S)
- [x] **Long lists.** Playlists, Liked and the other library lists load more while scrolling; playing from one queues the rest too, up to about 2,000 songs.
- [x] **Recent searches** when the search box is empty, stored on the phone and easy to clear. (S)
- [ ] **Add to / remove from playlist, create playlist.** (M)
- [ ] **Save a whole playlist or album offline**, with progress, only on Wi-Fi by default. (M)
- [ ] **Go to artist / go to album** from the player and the song menu. (S)
- [ ] **Reorder the queue** by dragging, with menu entries as the accessible alternative. (M)
- [ ] **Swipe** the mini player and cover for next / previous, and down to close the player. (S)
- [x] **Sleep timer**, including "stop at the end of this song". (S)

## Later

- [ ] **Android Auto and Bluetooth browsing** through a `MediaBrowserService`. (L)
- [ ] **Volume normalisation** using the loudness value YouTube already sends. (S)
- [ ] **Home as shelves** with their titles instead of one flat list. (M)
- [ ] **Several Google accounts at once**, not only profiles of one. The engine already sends the account index; the sign-in page needs an "add account" path. (M)
- [ ] **Home-screen widget** and a quick-settings tile. (M)
- [ ] **Resume from the headset** after the app was closed. (S)
- [ ] **Open and share `music.youtube.com` links.** (S)
- [x] **Settings menu**: language, and clear the cached songs. (S)
- [ ] **Cache size setting** (fixed at 256 MB today). (S)
- [ ] **Data saver:** a lower-bitrate stream on mobile data. (S)
- [ ] **More languages**, Spanish first. (S)
- [ ] **Listening history** sent to YouTube so recommendations keep learning: opt-in only. (M)

## Desktop parity

What the Android app does and the desktop app does not yet, checked against `main` on 2026-12-30.

- [x] **Search as you type.** Suggestions after 120 ms with songs, artists, albums and playlists; full song search added below after 700 ms without moving existing rows.
- [x] **Song radio.** Playing one song from search or Home fills the queue with similar ones (#10).
- [x] **Shuffle without repeats** (#11).
- [x] **Skip songs that fail** (#13).
- [x] **Gapless playback.** Prefetches the next queued HLS track straight into the 256 MB disk cache before the current track ends.
- [x] **Replay from disk.** 256 MB LRU audio cache under `<cache_dir>/audio-cache/` (#15).
- [x] **Remove one song from the queue** with `x` or `Delete` (#14).
- [x] **Portuguese interface.** Auto-detects `MINTUBE_LANG` / `LC_ALL` / `LC_MESSAGES` / `LANG` (`pt*`) via `mintube-core/src/i18n.rs`.

## Engineering

- [ ] **Emulator smoke test in CI:** launch, search, play, next song. (M)
- [ ] **Signed APKs on GitHub Releases**, with a signing key kept by the maintainer. (S)
- [x] **Canary for YouTube changes:** a 6-hourly resolver check (`canary.yml`) that runs `mintube-core doctor --json` and opens/closes a deduplicated `youtube-canary` issue when streams break. (S)

## Decided against

- **Bundled codecs, TLS or a UI toolkit:** the system's are smaller, patched by the vendor and cheaper on battery.
- **Background sync and update checks:** they wake the phone for nothing; F-Droid handles updates.
- **Animated backgrounds and visualisers:** they keep the screen and GPU busy.
