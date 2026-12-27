# Cleaning

```bash
detox scan all          # measure, delete nothing
detox clean all -n      # what would go
detox clean             # tick the targets
detox clean cache logs  # or name them
detox undo              # put it back
```

`scan` without a target measures the quick ones: `cache`, `pkg-cache`, `trash`,
`logs` and `xcode`.

## Targets on macOS

| Target | Contents | Losing it costs |
|---|---|---|
| `cache` | `~/Library/Caches` | nothing |
| `container-cache` | `Data/Library/Caches` of every sandboxed app | nothing |
| `logs` | `~/Library/Logs` | nothing |
| `ds-store` | `.DS_Store` files in the home directory | nothing |
| `homebrew` | Homebrew download cache (`brew cleanup --prune=all -s`) | nothing |
| `pkg-cache` | Global caches of npm, yarn, pnpm, bun, cargo, go, gradle, maven, pip, uv, SwiftPM, CocoaPods, composer, NuGet, pub | a download |
| `docker` | Unused containers, images and build caches — **never volumes** | a download |
| `xcode` | DerivedData, DeviceSupport (iOS/watchOS/tvOS), simulator caches | a build |
| `app-cache` | Chromium caches Electron apps and Chrome keep in Application Support (`Cache`, `Code Cache`, `GPUCache`, Service Worker caches) — only inside a real Chromium profile | nothing |
| `code` | Your projects' build dirs **trimmed, not removed**: `cargo sweep` (or stale profiles and incremental sessions), `node_modules/.cache`, `.next/cache`, `.turbo`, Python and Zig caches, then `pnpm store prune`, `uv cache prune`, `npm cache verify`, `cargo cache --autoclean`, `go clean -testcache` when installed. Stale = untouched for 14 days, or `-o DAYS` | a build |
| `xcode-archives` | Release archives and the dSYMs of builds you shipped — **left out of `all`** | your data |
| `trash` | `~/.Trash` | your data |
| `trash-all` | `~/.Trash` plus your own trash on every mounted volume | your data |
| `simulators` | iOS simulator devices — **left out of `all`** | a download |
| `ios-backups` | Local iPhone and iPad backups — **left out of `all`** | your data |
| `vm` | Colima, Lima, Podman, VirtualBox, Vagrant, Parallels images — **left out of `all`** | your data |
| `all` | Every target above except `xcode-archives`, `simulators`, `ios-backups` and `vm` |  |

The last column is not decoration: `scan` sorts by it, so the free wins come
first, and it decides how many times `clean` asks before acting. `xcode` and
`xcode-archives` are split for that reason alone — DerivedData is a build
away, while the dSYMs in an archive are the only ones that will ever
symbolicate the version already in someone's hands.

`container-cache` and `ios-backups` are invisible without Full Disk Access.
Rather than report them as empty, the tool says it cannot read them.

Docker is only cleaned when it is installed **and** the daemon answers;
otherwise the target is skipped with the reason. Same for Homebrew and Xcode.

The targets of Windows are on [their own page](Windows.md#targets).

## Leave recent files alone

```bash
detox clean cache --older-than 30
```

`-o`, `--older-than <DAYS>` skips anything touched in the last N days. A cache
an application is using right now is not worth reclaiming.

## Protect a path

```bash
detox clean all -x '~/Documents/archives/**'
```

To protect it for good, put it in the [configuration](Configuration.md).

## The disk is still full?

Cleaning moves files to the trash, and the trash still takes space:

```bash
detox clean trash       # empties it: this one cannot be undone
```
