# Scripting

- `--json` prints one JSON document on stdout. Progress goes to stderr.
- `--yes` answers the confirmations. Without a terminal, nothing is asked.
- A `clean` that names no target is an error, never a default cleanup.
- The exit code is 0 on success and 1 on failure.

## JSON output

Every document carries a `schema` number, bumped when a field changes meaning.

```bash
detox scan all --json | jq '.total'
detox scan all --json | jq '.targets[] | select(.risk == "cache")'
detox clean cache --json --yes | jq '{freed, trashed, disposal}'
detox orphans --json | jq '.leftovers[0]'
detox history --json | jq '.runs[] | select(.disposal == "trash") | .id'
detox files dev --json | jq '[.residue[].bytes] | add'
detox ram --json | jq '.groups[] | select(.autostart) | .name'
detox inspect spotify --json | jq '.group.processes[].args'
detox agents list --json | jq '.agents[] | select(.apple == false) | .label'
```

## Progress

Long operations draw a progress bar or a spinner **on stderr**, so stdout stays
pipeable and `--json` stays parseable:

```
Measuring ████████████░░░░░░░░░░░░ 12/24  ~/dev/extension
Looking for projects ⠹ 3481  ~/dev/game
```

It is disabled with `--quiet`, with `--json`, and whenever stderr is not a
terminal. `--color always` forces it back on.
