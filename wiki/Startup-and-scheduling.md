# Startup and scheduling

## Applications that open at login

```bash
detox agents login             # tick the ones to stop
```

It prints the command that puts each one back.

## Background agents

Updaters and helpers hide in `launchd`, not in the login items.

```bash
detox agents list --third-party
detox agents disable com.docker.helper
detox agents enable com.docker.helper
detox agents remove com.docker.helper    # its definition goes to the trash
```

Apple's agents are never touched, even with `--all-third-party`.

## Be warned before it hurts

```bash
detox watch on
detox watch          # is it on?
detox watch off
```

A check every 15 minutes, and a notification when the disk is nearly full, the
memory pressure rises or the swap fills up. The same alert is not repeated for
two hours.

## Clean on a schedule

```bash
detox schedule                              # what is scheduled
detox schedule weekly -t cache logs pkg-cache
detox schedule daily --at 4
detox schedule off
```

A scheduled run answers its own confirmations, so the second gate never gets a
chance to protect anything. That shapes what it is allowed to do:

- targets that hold **data** are refused — `trash`, `ios-backups`, `vm`;
- `--purge` cannot be scheduled: an unattended run
  uses the trash;
- it writes to `~/.local/state/detox/schedule.log`, and every run still
  lands in the journal, so `detox history` covers what happened while you were
  away.

Without `-t`, a scheduled run cleans `cache` and `logs`, at 3 in the morning.

## One-off operations

| Command | Effect | sudo |
|---|---|---|
| `detox sys dns` | flush the DNS cache | yes |
| `detox sys spotlight` | rebuild the Spotlight index | yes |
| `detox sys memory` | free inactive memory | yes |
| `detox sys snapshots` | purge local Time Machine snapshots | |
| `detox sys simulators` | delete simulators whose runtime is gone | |
| `detox sys exclude-builds` | keep `target`, `node_modules`… out of Time Machine | |
| `detox sys updates` | list macOS updates | |

Those that need `sudo` offer to run themselves again with it.
