# Windows

A first, **read-only** port: it measures and shows, and removes nothing.

| Works | Refused for now |
|---|---|
| the home screen (`detox`) | `clean`, `uninstall`, `undo` |
| `detox scan` | `ram`, `top`, `doctor` |
| `detox storage` | `agents`, `sys`, `schedule`, `watch` |
| `detox completions` | everything else |

Neither the registry nor the services are read or changed.

## Install

```powershell
cargo install --git https://github.com/Sn0wAlice/detox
```

Every [CI run](https://github.com/Sn0wAlice/detox/actions/workflows/ci.yml) also
builds `detox.exe` (artifact `detox-windows`, needs a GitHub account). It is not
signed, so SmartScreen may warn about it.

## Targets

| Target | Contents |
|---|---|
| `temp` | your temporary files and those of Windows |
| `app-cache` | caches of browsers, Electron apps and Spotify |
| `pkg-cache` | npm, yarn, pnpm, pip, uv, NuGet, gradle, maven, cargo, go |
| `trash` | the Recycle Bin |
| `updates` | what Windows Update downloaded |
| `shaders` | shaders compiled by the graphics drivers |
| `crash-dumps` | crash dumps and error reports |
| `logs` | Windows setup, servicing and update logs |
| `thumbs` | thumbnail and icon caches of Explorer |
| `docker` | unused containers, images and build caches |

`detox scan` alone measures `temp`, `app-cache`, `pkg-cache` and `trash`;
`detox scan all` measures them all.

Some of these folders are only readable by an administrator. When one is
refused, `detox` says so.

## What has been tested

The scan and the measuring code run on Windows in CI, junctions and hard links
included. Not tried yet: OneDrive, several drives, an account that is not an
administrator.
