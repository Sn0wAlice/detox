# Troubleshooting

### It says "unreadable" or "could not be read"

macOS hides these folders from your terminal. Run `detox doctor --fix`, turn on
your terminal application, and restart it.

### I cleaned, and the free space did not move

The files are in the trash. `detox clean trash` empties it, for good.

If the gap remains, the files may have been APFS clones that shared their
blocks: see [How sizes are measured](How-sizes-are-measured.md).

### "System & hidden" is huge

It is macOS plus what your terminal cannot read. Give it Full Disk Access, then
look again. See [Disk space](Disk-space.md#what-is-system--hidden).

### I removed something I needed

```bash
detox history
detox undo
```

It works as long as the trash has not been emptied.

### `undo` says there is nothing to put back

The trash was emptied, or the run deleted for good: `--purge`, `trash`,
`ds-store`, and what Docker, Homebrew or a language's own tool removes.

### Docker, Homebrew or Xcode is skipped

It is not installed or, for Docker, not running. The reason is printed.

### An unknown command, or no menu

You probably have version 1.1.2 or earlier, the old `detox-mac`. See
[Installation](Installation.md).

### Something else

[Open an issue](https://github.com/Sn0wAlice/detox/issues) with the output of
`detox --version` and the command you ran. Remove private paths first.
