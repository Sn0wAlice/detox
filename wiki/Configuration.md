# Configuration

`~/.config/detox/config.toml` (or `$DETOX_CONFIG`), all optional:

```toml
# Paths that must never be touched, whatever the command.
# `*` stays inside a path segment, `**` crosses directories, a bare name
# matches any single component.
exclude = [
  "~/Documents/archives/**",
  "**/.venv",
  ".env",
]

# What a deletion does: "trash" (default) or "purge".
disposal = "trash"

# Targets used by `clean` and `scan` when none is given.
default_targets = ["cache", "logs", "pkg-cache"]

# Ask a second time before anything irreversible. Default: true.
confirm_twice = true

# Leave alone anything touched in the last N days. Default: 0 (everything).
# 30 is a good value for a scheduled run: it is what macOS itself uses to
# empty the trash.
min_age_days = 0
```

A line the parser cannot make sense of is **reported and ignored**, never
guessed at — a misspelled `disposal` leaves the safe default in place rather
than silently doing something else. `--no-config` skips the file entirely.

## Options valid everywhere

| Option | Effect |
|---|---|
| `-n`, `--dry-run` | measure and show, change nothing |
| `-y`, `--yes` | answer yes to every confirmation |
| `--purge` | delete for good instead of moving to the trash |
| `-x`, `--exclude <GLOB>` | never touch paths matching this glob (repeatable) |
| `--no-config` | ignore the configuration file |
| `-q`, `--quiet` | print warnings and errors only |
| `--json` | JSON on stdout |
| `--color <auto\|always\|never>` | colour; `NO_COLOR` is honoured too |

## Where things are

| Path | What |
|---|---|
| `~/.config/detox/config.toml` | settings |
| `~/.local/state/detox/journal` | one file per run that removed something |
| `~/.local/state/detox/schedule.log` | output of the scheduled runs |

`XDG_CONFIG_HOME` and `XDG_STATE_HOME` are honoured for the settings and the
journal.
