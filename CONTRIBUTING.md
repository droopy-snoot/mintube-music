# Contributing — Multi-Agent Pipeline

`main` is **protected**. Direct pushes, force-pushes, and branch deletions are disabled on GitHub. Every change — from humans or agents — lands through a Pull Request gated by **`ci-gate`**.

## 1. Three-Agent Track & Branch Rules

Each concurrent agent works in its **own `git worktree`** on a **track-prefixed branch** so parallel sessions never fight over `.git/index` or overwrite each other's files.

| Agent / Track | Branch prefix | Suggested worktree | Owned paths |
| --- | --- | --- | --- |
| **Claude — Android** | `android/<topic>` | `../wt-android` | `android/`, `fastlane/`, `packaging/fdroid/`, `.github/workflows/android.yml` |
| **Gemini — KDE** | `kde/<topic>` | `../wt-kde` | KDE/desktop integration, `src/linux.rs`, `packaging/linux/`, `scripts/` |
| **Gemini — Arch / Wayland** | `hypr/<topic>` | `../wt-hypr` | `mintube-core/`, `src/`, `scripts/`, `README.md`, `assets/` |

### Start a task cleanly

```sh
git fetch origin
git worktree add -b hypr/my-change ../wt-hypr origin/main
cd ../wt-hypr
```

When finished:

```sh
git push -u origin HEAD
gh pr create --fill
gh pr merge --squash --auto --delete-branch
```

Once merged, remove the temporary worktree:

```sh
cd -
git worktree remove ../wt-hypr
```

## 2. Shared-File Coordination

`mintube-core/src/innertube.rs`, `mintube-core/src/auth.rs`, `Cargo.toml`, and `README.md` are shared across tracks:
- **Keep PRs small and focused** — one logical change per PR.
- **Rebase onto `origin/main`** before merging (branch protection requires branches to be up to date).
- Note that changes to `mintube-core/src/auth.rs` or `mintube-core/src/innertube.rs` **automatically trigger `android-build`** in CI so desktop changes cannot silently break the Android APK.

## 3. Automated CI Gate (`.github/workflows/ci.yml`)

Every PR runs path-aware checks and reports into a single required check **`ci-gate`**:

| Job | When it runs | What it verifies |
| --- | --- | --- |
| `hygiene` | Always | Rejects tracked `cookies.txt`, `.env`, `target/`, `dist/`, `.part`, long `SAPISID=` tokens, and runs `sh -n` on scripts |
| `core-linux` | Desktop/Core/CI changes | `cargo test --locked` + `cargo build --locked` (`mintube-music` & `mintube-core`) |
| `core-windows` | Desktop/Core/CI changes | `cargo test --locked` on `windows-latest` |
| `android-build` | Android / shared auth / `innertube.rs` / CI changes | `cargo test --locked` + unsigned APK build in `android/apk` |
| `ci-gate` | Always (required) | Fails if `hygiene` fails or any triggered job fails/cancels |

## 4. Release Trains (Tag-Only)

Never publish artifacts from arbitrary branches. Cut releases **only** from a green `main` commit:

| Release | Tag format | Workflow |
| --- | --- | --- |
| **Desktop / Core (Windows + Linux)** | `vX.Y.Z` | `.github/workflows/release.yml` → `.exe`, `.zip`, `.tar.gz`, `SHA256SUMS.txt` |
| **Android APK** | `android-vX.Y.Z` | `.github/workflows/android.yml` → unsigned APK artifact (must match `android:versionName`) |

```sh
# Desktop release (after version bump PR is merged to main):
git fetch origin
git tag -a v1.0.1 origin/main -m "MinTube Music v1.0.1"
git push origin v1.0.1
```

## 5. Never Commit
- `cookies.txt`, `.env`, or any real `SAPISID` / Google session value
- `target/`, `mintube-core/target/`, `android/target/`, or `dist/`
- Personal emails (use `225957872+droopy-snoot@users.noreply.github.com`)
