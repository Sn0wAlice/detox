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

### What is "System & other"?

**Everything no category claims.** It is not only macOS. It holds the system
itself, swap, and also a lot that is yours: `~/.cache`, `Application Support`,
virtual machines, `/private/tmp`, Homebrew.

It is a subtraction (used space minus the categories), so it cannot be opened.
To see what is in there:

```bash
du -xhd 1 ~/.cache ~/Library/Application\ Support 2>/dev/null | sort -rh | head -20
```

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
