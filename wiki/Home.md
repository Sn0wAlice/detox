# detox

`detox` shows what fills your machine and what eats its memory, cleans what can
be cleaned, and lets you take it back. One program, in the terminal, written in
Rust.

New here? [Install it](Installation.md), then run `detox` on its own: the
[full-screen interface](Full-screen-interface.md) covers everything below.

## What do you want to do?

| I want to… | Command | Page |
|---|---|---|
| know what is wrong right now | `detox doctor` | [Memory](Memory.md) |
| see what fills the disk | `detox storage` | [Disk space](Disk-space.md) |
| know what can be cleaned, touching nothing | `detox scan all` | [Cleaning](Cleaning.md) |
| clean it | `detox clean` | [Cleaning](Cleaning.md) |
| take back a cleanup | `detox undo` | [Safety](Safety.md) |
| clear old `target` and `node_modules` | `detox files clean` | [Build residue](Build-residue.md) |
| find what eats the memory | `detox top` | [Memory](Memory.md) |
| remove an application properly | `detox uninstall <app>` | [Uninstalling](Uninstalling.md) |
| stop things from starting with the session | `detox agents login` | [Startup and scheduling](Startup-and-scheduling.md) |
| clean every week without thinking about it | `detox schedule weekly` | [Startup and scheduling](Startup-and-scheduling.md) |
| protect a folder for good | `exclude = […]` | [Configuration](Configuration.md) |
| use it in a script | `--json` | [Scripting](Scripting.md) |

## Three rules it follows

1. **Deletions go to the trash** unless you ask otherwise, and a journal
   remembers where everything came from. The few exceptions are listed in
   [Safety](Safety.md).
2. **What cannot be read is never shown as empty.** It is reported as
   unreadable.
3. **`-n` changes nothing**, on every command.

## Which system?

| | macOS | Linux | Windows |
|---|---|---|---|
| Home screen, `scan`, `storage` | yes | yes | yes |
| Everything else | yes | [yes, a few differences](Linux.md) | [what has an equivalent](Windows.md) |
