# Linux

Every command works, or says why it means nothing here. Nothing is ever run
with `sudo` on `detox`'s own initiative: what needs root is shown with the
command to type. The two exceptions ask first: `sys dns` and `sys memory`.

## Install

```bash
cargo install --git https://github.com/Sn0wAlice/detox
```

No library and no command is required, not even `ps`: processes, memory and
disks are read from `/proc`, `/sys` and `df`.

## Targets

| Target | Contents | In `all` |
|---|---|---|
| `cache` | `~/.cache`, less what `pkg-cache` holds | yes |
| `container-cache` | caches of Flatpak (`~/.var/app/*/cache`) and Snap applications | yes |
| `app-cache` | Chromium caches in `~/.config`: Electron apps, Chrome | yes |
| `pkg-cache` | npm, yarn, pnpm, bun, pip, uv, cargo, go, gradle, maven, NuGet, Hugging Face… | yes |
| `trash` | your trash | yes |
| `trash-all` | your trash, plus yours on every mounted volume | no |
| `logs` | `~/.xsession-errors`, Xorg, npm and Electron logs | yes |
| `docker` | unused containers, images and build caches, never volumes | yes |
| `code` | old build folders of your projects | yes |
| `sys-packages` | packages apt, dnf, zypper, pacman or apk downloaded | yes, as root |
| `journal` | files of the systemd journal older than 14 days | yes, as root |
| `vm` | libvirt, GNOME Boxes, VirtualBox, Vagrant, Lima, rootless Podman | no |

As an ordinary user, `sys-packages` and `journal` are measured, and `clean`
gives the command instead of running it:

```
System package downloads: needs root, run: sudo apt-get clean
```

## The trash

It is the one of the [freedesktop.org specification](https://specifications.freedesktop.org/trash-spec/latest/),
the same as Nautilus, Dolphin or Thunar: `~/.local/share/Trash`, and
`.Trash-<uid>` at the top of other volumes. Whatever `detox` puts there can be
restored from the file manager as well as with `detox undo`.

A file whose name is not valid UTF-8 is refused: the journal could not say
where it goes back.

## Storage

`detox storage` counts the disks of the machine, `/home` on a disk of its own
included. It leaves out what is not on them: `/proc`, `/sys`, a `/tmp` kept in
memory, network folders, container overlays, and whatever is mounted under
`/mnt`, `/media` or `/run`.

As an ordinary user, what is not yours cannot be read: it says so, and that
part shows under *System & hidden*.

Never moved to the trash: anything outside your home but the content of `/tmp`
and `/var/tmp`, your keys (`~/.ssh`, `~/.gnupg`, `~/.pki`, `~/.password-store`,
`~/.aws`, `~/.kube`, keyrings, KWallet), and the folders your session needs
(`~/.config`, `~/.local/share`…). What is inside those can be.

On btrfs, files shared by snapshots are counted in each of them, as `du` does.

## Memory

A process counts for its *PSS*: memory shared by several is split between them,
so the total adds up. For somebody else's process the kernel only gives the
resident size. The pressure is the kernel's own (`/proc/pressure/memory`); it is
*unknown* where the kernel does not keep it.

Accounts under 1000 and the parts of the session (shell, compositor, sound…)
are hidden without `--all`, and `kill` wants `--system` for them.

## Applications

`detox apps` lists Flatpak, Snap, AppImage (`~/Applications`, `~/AppImages`,
`~/.local/bin`), `/opt`, and the packages that have an entry in the menu, at the
size their manager announces.

`detox uninstall` removes an AppImage. For the others it gives the command of
their package manager, the only one to know what goes with them.

`detox orphans` finds the data of Flatpak and Snap applications that are gone.
Nothing sure can be said of what other packages left in `~/.config`.

`detox files downloads` goes by the date a file arrived, or was opened if that
came later. On a disk mounted with `noatime` only the first is known.

## Startup

| Command | On Linux |
|---|---|
| `agents list` | systemd units you or an installer wrote, and those enabled by packages |
| `agents disable`, `enable`, `remove` | `systemctl`, never on a unit that came with a package |
| `agents login` | applications the desktop opens (XDG autostart), hidden with `Hidden=true` |
| `schedule` | a systemd user timer; without systemd, the line to add to cron |
| `watch` | a systemd user timer, which warns with `notify-send` |
| `sys dns` | systemd-resolved or nscd, when one of them runs |
| `sys memory` | `drop_caches`: Linux gives that memory back by itself |
| `sys updates` | lists what the package manager knows of, without refreshing it |

`sys spotlight`, `sys snapshots`, `sys simulators` and `sys exclude-builds` only
mean something on macOS, and say so. So do the `.DS_Store`, Homebrew, Xcode and
iOS targets, which are not offered.

A user timer runs while you are logged in. For a machine nobody logs into:
`loginctl enable-linger`.

## What has been tested

In containers, as root and as an ordinary user: Debian 13 and Alpine, on x86-64
and ARM. The units, timers and the journal were tried on Debian 13 with systemd.

Not tried yet: a real desktop (its file manager's trash, notifications,
`^O`), real Flatpak and Snap applications, the package managers other than apt
and apk, several disks, btrfs and ZFS, a laptop's battery.
