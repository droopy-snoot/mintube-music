# Backlog

One list for the Android app and what it shares with the desktop. Every item has to respect the
rules that make this app worth using: pure Rust, tiny, no background work, no trackers.

Size: **S** an hour or so · **M** a session · **L** several sessions. Order inside a section is priority.

## Before publishing on F-Droid

- [x] **Search as you type.** Suggestions with playable songs after each short pause; the full song search is added underneath when typing stops.
- [x] **Switch profile.** Account button lists every channel of the account, with a tick on the active one.
- [ ] **Session expiry.** Long-lived logins must refresh themselves; when they cannot, say so and offer to sign in again instead of "Could not load". (M)
- [ ] **Restore the queue** after the system kills the app: song, position, shuffle and repeat. (S)
- [ ] **Test matrix:** Android 8, 10, 13 and 17; Bluetooth headset; a phone call during playback; headphones unplugged. (M)
- [ ] **One-hour battery run** on a real phone, compared with the official app. Publish the numbers, whatever they are. (S)
- [ ] **Segmented (HLS) fallback** when YouTube refuses the direct file after the first megabyte, as already seen on desktop. (M)

## Next

- [ ] **Like / unlike** from the player and the notification. (S)
- [ ] **Page title and "Play all / Shuffle"** at the top of an open playlist, album or artist. (S)
- [ ] **Long lists.** Playlists and Liked stop at the first page; load more while scrolling. (M)
- [ ] **Recent searches** when the search box is empty, stored on the phone and easy to clear. (S)
- [ ] **Add to / remove from playlist, create playlist.** (M)
- [ ] **Save a whole playlist or album offline**, with progress, only on Wi-Fi by default. (M)
- [ ] **Go to artist / go to album** from the player and the song menu. (S)
- [ ] **Reorder the queue** by dragging, with menu entries as the accessible alternative. (M)
- [ ] **Swipe** the mini player and cover for next / previous, and down to close the player. (S)
- [ ] **Sleep timer**, including "stop at the end of this song". (S)

## Later

- [ ] **Android Auto and Bluetooth browsing** through a `MediaBrowserService`. (L)
- [ ] **Volume normalisation** using the loudness value YouTube already sends. (S)
- [ ] **Home as shelves** with their titles instead of one flat list. (M)
- [ ] **Several Google accounts at once**, not only profiles of one. The engine already sends the account index; the sign-in page needs an "add account" path. (M)
- [ ] **Home-screen widget** and a quick-settings tile. (M)
- [ ] **Resume from the headset** after the app was closed. (S)
- [ ] **Open and share `music.youtube.com` links.** (S)
- [ ] **Cache size setting** and "clear cache" (fixed at 256 MB today). (S)
- [ ] **Data saver:** a lower-bitrate stream on mobile data. (S)
- [ ] **More languages**, Spanish first. (S)
- [ ] **Listening history** sent to YouTube so recommendations keep learning: opt-in only. (M)

## Desktop parity

What the Android app does and the desktop app does not yet, checked against `main` on 2026-12-30.

- [ ] **Search as you type.** Desktop: press `S`, type, press Enter, wait. Android: results appear at each short pause and mix songs, artists, albums and playlists; the full song list is added below when typing stops. Use `innertube::search_suggestions`; copy the timing and stale-answer rules from `typed`, `fetch_search` and `found` in `android/src/ui.rs`. (S)
- [ ] **Song radio.** Playing one song from search or Home fills the queue with similar ones. `innertube::fetch_radio` is ready; desktop never calls it. (S)
- [ ] **Shuffle without repeats.** Desktop picks at random at every skip, so songs can repeat and the song it prepared in advance is rarely the one that plays. Android shuffles the queue once and can restore the original order. (S)
- [ ] **Skip songs that fail.** Desktop shows an error and stops; Android moves on, and gives up after three in a row. (S)
- [ ] **Gapless playback.** Desktop only looks up the next song's link; Android downloads the song and hands it to the player before the current one ends. (M)
- [ ] **Replay from disk.** Android keeps the last 256 MB of played songs, so repeats need no network. Desktop streams them again. (M)
- [ ] **Remove one song from the queue.** Desktop can only clear all of it. (S)
- [ ] **Portuguese interface.** (M)

## Engineering

- [ ] **Emulator smoke test in CI:** launch, search, play, next song. (M)
- [ ] **Signed APKs on GitHub Releases**, with a signing key kept by the maintainer. (S)
- [ ] **Canary for YouTube changes:** a daily resolver check that opens an issue when streams break. (S)

## Decided against

- **Bundled codecs, TLS or a UI toolkit:** the system's are smaller, patched by the vendor and cheaper on battery.
- **Background sync and update checks:** they wake the phone for nothing; F-Droid handles updates.
- **Animated backgrounds and visualisers:** they keep the screen and GPU busy.
