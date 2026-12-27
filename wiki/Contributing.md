# Contributing

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

CI runs the three on macOS, and the first two on Linux. On Windows it runs Clippy and the tests of the
ported parts.

## Rules of the code

- A signal that is missing or refused is never shown as empty, nor as good news.
- Nothing is removed by a guess: a folder needs proof of what it is.
- `task/` does the work, `app/` shows it.

## Layout

```
src/
├── main.rs      entry point, exit code
├── cli.rs       command-line definition (clap)
├── config.rs    exclusions, disposal mode, defaults
├── migrate.rs   one-time move from the old name, detox-mac
├── theme.rs     colours, bars and filtering shared by the full screens
├── page.rs      the page a task of the menu runs in
├── tui.rs       who holds the terminal, checklists, yes / no switch
├── ui.rs        plain output: colours, progress bars, confirmations
├── app/         one view per command
├── sys/         system access: commands, files, machine, Windows API
└── task/        what each command does, independent of display
```

Tasks return serialisable structures and `app/` decides how they look. That is
what gives every command its `--json`.

## The wiki

These pages live in the repository, under [`wiki/`](https://github.com/Sn0wAlice/detox/tree/main/wiki).
Edit them there: `wiki/publish.sh` overwrites the GitHub wiki with them.
