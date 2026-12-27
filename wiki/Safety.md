# Safety

`detox` deletes files. It is built so that never happens by surprise, and
so that a mistake is not the end of the story.

## Deletion goes to the trash

By default nothing is destroyed: entries are **moved to `~/.Trash`** (on Linux,
to [the trash of your file manager](Linux.md#the-trash)), which
makes every cleanup reversible. The output says so, because "freed" would be a
lie — the blocks are still allocated until the trash is emptied:

```
  Moved to trash:  4.20 GB
  Still on disk until the trash is emptied — detox clean trash
  Changed your mind? detox undo
```

`--purge` deletes for good instead. The trash targets themselves always purge:
emptying the trash into the trash is not a thing.

Files on another volume cannot be moved to the user's trash; rather than
silently deleting them, the tool says so and points at `--purge`.

### What does not go through the trash

`undo` cannot bring these back:

- the trash itself (`trash`, `trash-all`) and the `.DS_Store` files;
- what Docker and Homebrew clean with their own commands;
- build residue removed by the language's own tool (`cargo clean`…), and what
  the package managers prune in `clean code`. They can be rebuilt or
  downloaded again.

On Linux, add `sys-packages` and `journal`: apt, dnf, pacman, zypper, apk and
`journalctl` clean their own files, and only when you run `detox` as root.

## Before it starts

Emptying the cache of a running application ranges from harmless to a corrupted
profile. The memory snapshot already knows who is running, so `clean` crosses
the two and says so:

```
! 3 running application(s) will lose their cache: Slack, Spotify, Visual Studio Code
! quit them first if you would rather not find out what that does.
```

## Asking twice

A confirmation before any destructive operation, as before — and a **second
one** whenever the run cannot be undone:

```
? Clean: cache?   No   Yes        y/n · ←→ · enter
! This cannot be undone — nothing goes to the trash: cache.
? Really?   Cancel   delete forever        ←→ then enter
```

The second one has no `y` shortcut and starts on `Cancel`: you have to move
onto the button and press Enter, so a stray key cannot get through. The second gate is asked when
`--purge` is in effect, when a target always purges, and when a target holds
your own data rather than cache. It is skipped by `--yes` — which prints a
warning line instead — and can be turned off in the configuration.

## The journal

Every run that removes something writes a file under
`~/.local/state/detox/journal`:

```bash
detox history          # what was removed, when, and whether it can come back
detox undo             # put the last run back
detox undo 20260918-230512
```

`undo` never overwrites: an original path that is occupied again is left alone
and reported, as is anything no longer in the trash. `history` checks the trash
as it is now — `undoable`, `partly 3/18`, `trash emptied` or `permanent` — and
`undo` refuses a run whose entries are all gone.

## And still

- **Dry run** (`-n`): exact measurement of what would go, zero modification.
- **Apple agents are never disabled nor removed**, even with `--all-third-party`,
  and **Apple applications are never uninstalled**.
- **Docker volumes are never pruned**: they hold your data.
- **iOS simulators and iOS backups are excluded from `all`**.
- **`trash-all` only touches your own trash** on each volume, never the other
  accounts' on that machine.
- Symlinks are never followed, when walking or when deleting.

## Exclusions

Nothing matching an exclusion is removed, listed or counted — it never reaches
the confirmation in the first place:

```bash
detox clean all -x '~/Documents/archives/**' -x '**/.venv'
detox files clean -x '~/dev/current-project/**'
```

Command-line exclusions add to the configured ones; one never replaces the
other, so `-x` can only ever protect more.
