# Memory

When a machine struggles, it is usually memory, not disk.

## What is wrong?

```bash
detox doctor
```

Memory pressure, swap, disk, uptime, battery, processes hogging the CPU, missing
Full Disk Access. Each finding comes with the command that fixes it.

## Live view

```bash
detox top
```

Memory and CPU by application, refreshed every 2 s, with the processes behind
each. Type to filter, `^S` sorts by CPU or memory, `enter` quits the application
under the cursor.

## Quit what you do not need

```bash
detox ram --quit     # tick the apps; they can save first, as from the Dock
detox ram --dev      # language servers, dev servers, daemons, VMs still running
```

In `--dev`, the tools whose editor is gone come ticked.

## The report

`detox ram` does what Activity Monitor does, more readably: it groups
processes **by parent application**, so an Electron app with fifteen helpers is
a single line.

```bash
detox ram                      # top 15 applications outside macOS
detox ram --detail             # with the processes of each group
detox ram --all                # include macOS and Apple applications
detox ram --min 100M --top 0   # everything above 100 MB
```

```
Memory
  Physical         16.00 GB — 9.64 GB used, 358.6 MB free, 5.37 GB inactive
  Swap             2.44 GB used of 4.00 GB
  Pressure         71% of memory free

Processes outside macOS (21 group(s) — 7.36 GB)
    1.    1.64 GB  Visual Studio Code                 14 proc.
    2.    1.60 GB  Claude                             27 proc.
    3.   796.0 MB  Spotify                            6 proc.
    4.    92.0 MB  Little Snitch                      starts at login · 1 proc.
    5.    19.0 MB  WiFiman Desktop                    starts at login · 1 proc.
```

- A process with no bundle (`node`, `rust-analyzer`, `zsh`…) is attached to the
  application that launched it — but never to a system parent, otherwise
  everything would end up under `launchd`.
- **`starts at login`** marks an application launched by a `launchd` agent:
  that is where updaters and background daemons hide. Stop one with
  `detox agents disable <label>`.
- The figure shown is the real footprint (`top`), the one Activity Monitor
  reports; `ps` is the fallback when it is unavailable.

## Understanding one application

```bash
detox inspect 2            # the 2nd group of the last detox ram
detox inspect spotify      # by name
detox inspect claude       # `claude` (CLI) and `Claude` (app) stay distinct
detox inspect spotify -s   # without command lines
```

```
Spotify
  Bundle           /Applications/Spotify.app
  Memory           855.0 MB — 6 processes
  CPU              0.7% (average since launch)

    266.0 MB  Spotify [939]                                    0.6% · 3d 0h
    ├─   339.0 MB  Spotify Helper (Renderer) [1288]            0.0% · 3d 0h
    │              --type=renderer --user-data-dir=/Users/…
    └─    20.0 MB  Spotify Helper [1248]                       0.0% · 3d 0h
                   --type=utility --utility-sub-type=storage.mojom.StorageService
```

The tree follows the real parent/child chain, and the arguments
(`--type=renderer`, `--type=gpu-process`…) say what each helper is for. When
the application is started by a `launchd` agent, its label is printed together
with the command that disables it.

The `%` is the average CPU since the process started (what `ps` reports), not an
instant sample: that is what exposes a background process grinding away.

## Stopping a whole application

The numbers in the left column are shortcuts for `kill`:

```bash
detox kill 3               # the 3rd group of the last detox ram
detox kill discord         # by name
detox kill vs code         # `vs code` finds `Visual Studio Code`
detox kill spotify --force # SIGKILL, when SIGTERM was not enough
detox kill -n discord      # dry run: lists the targeted processes
```

`kill` sends `SIGTERM` to **every** process of the group, roots first so that
helpers shut down cleanly, then checks who survived.

- A number is only a shortcut to a **name**: the target is resolved again and
  printed before the confirmation, so a ranking that moved between two commands
  can never kill the wrong application.
- An ambiguous name is never guessed: the candidates are listed.
- macOS components are refused without `--system`.
- `detox` never kills itself; when the target holds the terminal running the
  command, it says so before asking.
