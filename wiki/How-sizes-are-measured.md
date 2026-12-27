# How sizes are measured

Sizes are the **blocks the files occupy**, not their apparent length — the same
thing `du` reports, and the same thing you get back. That matters more than it
sounds:

- a sparse file is counted for what it takes, not for the hole it declares;
- a transparently compressed file is counted compressed;
- a file reachable through several **hard links** is counted once, which is the
  difference between a plausible number and a wild one on a pnpm or npm store.

iCloud files that have been **evicted** from the disk are recognised (by the
`SF_DATALESS` flag, or the `.icloud` placeholder) and left out of every total:
they take no space here, and deleting one would remove the real file from
iCloud, on every device.

APFS **clones** are the one case that cannot be detected: two files sharing
their blocks after a copy-on-write copy each report their full size, and no
per-file API says otherwise. That is a known overstatement, not a silent one.

After a cleanup, the free space is read again and the difference printed next
to what was announced. It is the line that keeps the rest of the tool honest —
a measurement bug, a clone or purgeable space shows up here as a gap instead of
hiding behind a confident total.

A directory that cannot be read is **never counted as empty**. It is reported,
and the totals say how many were missed:

```
  Sandboxed app caches         — unreadable — grant Full Disk Access to your terminal
! 470 directories could not be read — grant Full Disk Access to your terminal
```

## Speed

The walk is spread over a few threads pulling from one shared pile of
directories, rather than splitting only the top level — a home directory is
never balanced, and splitting the top of it leaves most threads idle. Each
directory is read with `getattrlistbulk(2)`: names, types, sizes and inodes of
a whole batch of entries in one system call, instead of one `lstat` per file.

The `.DS_Store` sweep skips hidden directories and build trees (`target`,
`__pycache__`), where Finder never leaves one — on a developer's machine that
is most of the home directory. Targets are measured side by side, `mdls` is
asked once for a whole list, and Info.plist files are read directly.

| On a 1.1M-file home directory | 1.0.1 | 1.1.0 |
|---|---:|---:|
| `scan all` | 14.5 s | 2.3 s |
| `apps --unused 90` | 0.85 s | 0.45 s |
| `orphans` | 0.82 s | 0.54 s |
| `files downloads` | 0.36 s | 0.07 s |
| `files dev` | 0.44 s | 0.32 s |
| `ram` | 0.70 s | 0.56 s |

A `clean` that follows a `scan` within ten minutes reuses the figures the scan
already paid for, entry by entry, and only re-measures what has been touched
since. That turns the second disk walk into a file read:

```
$ detox clean pkg-cache -n     # cold
0.41s
$ detox scan pkg-cache && detox clean pkg-cache -n
0.004s
```
