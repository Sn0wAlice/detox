# Windows

Same commands as on macOS, with what Windows has instead. What does not exist
there says so, and changes nothing.

| Command | On Windows |
|---|---|
| `detox`, `scan`, `storage`, `top`, `history`, `files` | same |
| `clean`, `undo` | through the Recycle Bin: Explorer can restore from it too |
| `ram`, `inspect` | same; the memory is each program's own |
| `kill`, `ram --quit` | closes the windows, so that programs can save; `--force` ends them |
| `doctor` | no battery wear, no swap warning: the page file grows |
| `apps` | what *Settings › Apps* lists; the size is measured, or marked as declared by the installer |
| `uninstall` | runs the program's own uninstaller; `undo` cannot bring it back |
| `orphans` | data of Store applications only: nothing says whom the rest belongs to |
| `agents` | the `Run` keys and the *Startup* folders, turned on and off like the Task Manager does; services are listed only |
| `schedule`, `watch` | two tasks of the Task Scheduler, `detox cleanup` and `detox watch` |
| `sys dns`, `sys updates` | same; `updates` lists and installs nothing |
| other `sys` commands | do not apply, and say why |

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
| `temp` | your temporary files and those of Windows, untouched for a day |
| `app-cache` | caches of browsers, Electron apps and Spotify |
| `pkg-cache` | npm, yarn, pnpm, pip, uv, NuGet, gradle, maven, cargo, go |
| `trash` | the Recycle Bin, on every drive |
| `updates` | what Windows Update downloaded |
| `shaders` | shaders compiled by the graphics drivers |
| `crash-dumps` | crash dumps and error reports |
| `logs` | Windows setup, servicing and update logs |
| `thumbs` | thumbnail and icon caches of Explorer |
| `docker` | unused containers, images and build caches |

`detox scan` alone measures `temp`, `app-cache`, `pkg-cache` and `trash`;
`detox scan all` measures them all.

`updates` and `logs` need a terminal run as administrator. When something is
refused, `detox` says so.

## What is never removed

- Windows, `Program Files`, `ProgramData` and your profile themselves, and the
  folders they rely on;
- keys: `.ssh`, `.gnupg`, and the certificates and passwords Windows keeps;
- what a junction or a symbolic link leads to: only the link goes;
- OneDrive files that are only online: removing one removes it everywhere.

Exclusions accept `\` and `/`. In `config.toml`, write paths between single
quotes: `exclude = ['C:\Work', '~/Documents']`. A configuration that cannot be
read stops every removal, rather than losing its exclusions.

## Good to know

- A file in use cannot be removed: it is left there, and reported.
- *Last used* comes from the Start menu, the taskbar and Explorer, or from the
  application's data. Windows does not count a program started from a terminal.
- The size of a folder counts hard links once, where `robocopy` and Explorer
  count each name.
