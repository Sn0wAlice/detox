# Disk space

## Browse it

```bash
detox storage
```

One screen, by category. Open a folder to go deeper, until you find what takes
the space.

| Key | Effect |
|---|---|
| `→` `←` | open a folder, go back |
| any letter | filter |
| `space` | mark |
| `^A` | mark all, or none |
| `^T` | map or list |
| `^O` | show in Finder (Explorer on Windows) |
| `^D` | move what is marked to the trash (macOS) |
| `esc` | clear the filter, unmark, then quit |

Sizes appear as they are measured. Until a category is complete, its figure is a
minimum: `≥27.51 GB`.

### The categories on macOS

| Category | What it holds |
|---|---|
| Apps | `/Applications`, `~/Applications` |
| Developer | Homebrew, `~/.cache`, cargo, npm, gradle, Xcode data… |
| Containers & VMs | Docker, OrbStack, Apple's `container`, UTM, Colima, Lima, Parallels… |
| Documents | Documents, Desktop, Downloads, iCloud Drive and other cloud folders |
| Media | Pictures, Movies, Music |
| App data | Application Support, sandboxed apps, Mail, Messages |
| Caches | `~/Library/Caches` |
| Temporary | `/private/tmp`, `/private/var/folders` |
| Home folder | everything else in your home |
| System | `/Library`, `/private`, `/opt`, swap, Siri and dictation files… |
| Trash | `~/.Trash` |

Each file is in one category only, the most precise.

### What is "System & hidden"?

What is left once the categories are taken off the used space: macOS itself, and
the folders your terminal is not allowed to read. It cannot be opened.
[Full Disk Access](Installation.md#full-disk-access-macos) makes it smaller.

### What can go to the trash

Your own files, applications and `/private/tmp`. `^D` refuses system files, the
folders directly in `~/Library`, and those that hold your keys (`~/.ssh`,
`~/.gnupg`, the keychains).

## Large files

```bash
detox files large                             # over 500 MB, in your home
detox files large --min 2G --path ~/Movies
```

## Downloads

```bash
detox files downloads                      # installers untouched for 180 days
detox files downloads --older-than 30
detox files downloads --all                # every file, not only installers
detox files downloads --clean
```

```
In ~/Downloads, untouched for 180 day(s) (10 — 12.85 GB)
    1.    9.61 GB  ~/Downloads/old-project                          221d
    2.    2.57 GB  ~/Downloads/Telegram Lite                        190d
```

The age is the last time the file was **opened**, which is the question. A
modification time only knows when it was downloaded, and an installer is
written once whether it was ever run or not.

## Applications

```bash
detox apps --top 30
detox apps --unused 90      # the ones you stopped opening
```

How that date is worked out, and how to remove one:
[Uninstalling](Uninstalling.md).
