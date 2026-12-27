# Installation

## From source

You need [Rust](https://rustup.rs) 1.88 or later.

```bash
cargo install --git https://github.com/Sn0wAlice/detox
```

Or from a clone:

```bash
git clone https://github.com/Sn0wAlice/detox.git
cd detox
cargo install --path .
```

`cargo install` puts `detox` in `~/.cargo/bin`, which must be in your `PATH`.

## From a release

The [releases](https://github.com/Sn0wAlice/detox/releases) hold macOS archives
for Apple silicon (`aarch64`) and Intel (`x86_64`), each with its SHA-256.

> Version 1.1.2 and earlier are the old `detox-mac`: no menu, no `doctor`, no
> `top`, no `storage`. Until a newer release is out, install from source.

## Full Disk Access (macOS)

macOS hides some folders from the terminal: sandboxed app caches, iPhone
backups, Mail, the trash. Without access, `detox` says it cannot read them.

```bash
detox doctor --fix     # opens the right settings page when access is missing
```

Turn on your terminal application there, then restart it.

## Shell completions

```bash
detox completions zsh > ~/.zsh/completions/_detox
```

bash, zsh, fish, elvish and powershell are supported. For zsh, the folder must
be in your `fpath`.

## Coming from detox-mac

```bash
cargo uninstall detox-mac
cargo install --git https://github.com/Sn0wAlice/detox
```

The configuration, the journal and the scheduled agents are carried over on the
first run. `DETOX_MAC_CONFIG` is still read when `DETOX_CONFIG` is not set.

## Uninstalling detox

Remove its agents first, while the program is still there to do it:

```bash
detox schedule off
detox watch off
cargo uninstall detox
```

What is left is `~/.config/detox` (your settings) and `~/.local/state/detox`
(the journal `undo` relies on).
