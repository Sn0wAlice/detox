<p align="center">
  <img src=".github/banner.svg" alt="detox" width="820">
</p>

<p align="center">
  <a href="https://github.com/Sn0wAlice/detox/actions/workflows/ci.yml"><img src="https://github.com/Sn0wAlice/detox/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-5fafff" alt="License: GPL-3.0-or-later"></a>
</p>

**detox** shows what fills your machine and what eats its memory, cleans what
can be cleaned, and lets you take it back. Open source, in the terminal, written
in Rust.

```bash
detox            # the full-screen menu: everything is in there
detox storage    # what fills the disk, folder by folder
detox doctor     # what is wrong right now, and the command that fixes it
detox clean      # tick what to clean, it goes to the trash
detox undo       # actually, no
```

## Install

With [Rust](https://rustup.rs) 1.88 or later:

```bash
cargo install --git https://github.com/Sn0wAlice/detox
```

| System | State |
|---|---|
| macOS | everything |
| Linux | everything that has a meaning there: [what differs](wiki/Linux.md) |
| Windows | everything that has an equivalent there: [what differs](wiki/Windows.md) |

Version 1.1.2 and earlier are the old `detox-mac`. Coming from it? Read
[this first](wiki/Installation.md#coming-from-detox-mac).

## What it does

| | Commands | Guide |
|---|---|---|
| **Disk** | `storage`, `files large`, `files downloads`, `apps` | [Disk space](wiki/Disk-space.md) |
| **Cleaning** | `scan`, `clean`: caches, logs, trash, Docker, Xcode… | [Cleaning](wiki/Cleaning.md) |
| **Projects** | `files dev`, `files clean`: old `target`, `node_modules`… | [Build residue](wiki/Build-residue.md) |
| **Memory** | `doctor`, `top`, `ram`, `inspect`, `kill` | [Memory](wiki/Memory.md) |
| **Applications** | `uninstall`, `orphans` | [Uninstalling](wiki/Uninstalling.md) |
| **Startup** | `agents`, `schedule`, `watch`, `sys` | [Startup and scheduling](wiki/Startup-and-scheduling.md) |
| **Second thoughts** | `history`, `undo` | [Safety](wiki/Safety.md) |

`detox <command> --help` lists the options of each one.

## Is it safe?

- **`-n` changes nothing**, on every command: it shows what would happen.
- **Files go to the trash**, and `detox undo` puts them back while they are
  there.
- **Emptying the trash, or `--purge`, asks twice**: those cannot be undone.
- **Docker volumes and Apple's own agents and applications** are never touched.
- **What cannot be read is reported**, never counted as empty.

The details, and the exceptions: [Safety](wiki/Safety.md).

## Documentation

Everything is in the **[wiki](wiki/Home.md)**: the
[full-screen interface](wiki/Full-screen-interface.md),
[configuration](wiki/Configuration.md), [scripting with JSON](wiki/Scripting.md),
[how sizes are measured](wiki/How-sizes-are-measured.md),
[troubleshooting](wiki/Troubleshooting.md) and
[contributing](wiki/Contributing.md).

## License

[GPL-3.0-or-later](LICENSE)
