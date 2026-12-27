# Uninstalling

Dragging an application to the trash leaves its settings, caches and agents
behind. `uninstall` takes the application *and* what it scattered around.

```bash
detox uninstall "Tor Browser"
detox uninstall spotify -n          # see what would go
```

```
Tor Browser — 479.6 MB
  Identifier       org.torproject.torbrowser

    479.6 MB  application    /Applications/Tor Browser.app
        4 KB  preferences    ~/Library/Preferences/org.torproject.torbrowser.plist
```

- An exact name wins outright, so `Notes` never drags in `Notes Helper`; an
  ambiguous one is refused with the list of candidates.
- A **running** application is refused, not killed: removing it out from under
  itself leaves half a process working against files that no longer exist.
- Its `launchd` agents are unloaded before their definitions disappear.
- Everything goes to the trash like any other deletion, and `undo` puts it back.

## Which one to remove?

```bash
detox apps --unused 90
```

```
Applications untouched for 90 day(s) (4 — 1.21 GB)
    696.0 MB  Google Chrome Canary               last active 100d ago
    435.6 MB  OBS                                last active 101d ago
     56.8 MB  WiFiman Desktop                    last active 148d ago
     46.5 MB  uBlock Origin Lite                 last active 152d ago
```

Size alone says which application is big. Size next to the last time it ran
says which one to actually remove — and that date is the part worth being
careful about:

- `last opened Nd ago` is Spotlight's own launch record,
  `kMDItemLastUsedDate`. The direct answer, when it exists.
- `last active Nd ago` means no launch is on record, but the application's
  preferences, caches or saved state were written then, which takes a running
  application. macOS lets the launch date lapse on anything not opened
  recently, so on a machine with real history this is most of the list.
- `no trace of use, installed Nd ago` is an absence rather than a finding:
  nothing here remembers it running, so the count is how long the bundle has
  sat there. An application installed last week cannot be a year idle, and it
  will not appear under `--unused 365`.

An application that cannot be dated at all is left out of the list rather than
counted as unused. Being unrecognised is not evidence of disuse, and a tool
that offers to delete things has no business guessing in that direction.

## Leftovers of applications already gone

```bash
detox orphans                  # list them
detox orphans --clean          # remove them, after two confirmations
detox orphans --clean com.acme.app
```

```
Leftovers of uninstalled applications (35 — 2.2 MB)
    1.     1.3 MB  com.xamarin.fontconfig               cache
    2.     404 KB  com.example.Notes                    container
    3.     252 KB  dev.example.tool                     support
```

Matching is deliberately conservative, because guessing here means eating
someone's data:

- A directory is only attributed when its **name is a bundle identifier**
  (`com.acme.app`, two dots at least). A hand-named directory —
  `Application Support/Sublime Text` — is never claimed, so the list is
  **shorter than what is really there**, by design.
- An identifier related to an installed one counts as installed: helpers,
  frameworks and extensions belong to their application, and so does anything
  from the **same vendor** — `com.docker.install` is not a leftover while
  `com.docker.docker` is installed.
- Installed means more than `/Applications`: preference panes count, and so do
  the applications that live inside `Application Support` — updaters, embedded
  CLIs — which is what keeps Chrome's updater off the list.
- Group containers are matched under their real identifier, team prefix and
  `group.` marker removed.
- Apple identifiers are never listed.

Places searched: `Application Support`, `Containers`, `Group Containers`,
`Caches`, `Logs`, `HTTPStorages`, `WebKit`, `Preferences`,
`Saved Application State`, `Cookies`, `LaunchAgents`.
