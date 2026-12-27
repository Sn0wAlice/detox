# Full-screen interface

Run `detox` without a command.

- **Top:** disk, memory and swap, live.
- **Left:** every task.
- **Right:** what the selected task would look at, such as the doctor's
  findings, the heaviest apps, the last measured targets or the journal.

Enter runs the task on a page of its own: progress, questions and results stay
in full screen. Commands typed in the shell (`detox scan`) print plain text,
for pipes and scrollback.

## Keys

| Key | Effect |
|---|---|
| any letter | filter |
| `↑` `↓` | move |
| `enter` | run, open or confirm |
| `space` | tick |
| `^A` | tick all, or none, of what the filter shows |
| `esc` | clear the filter, then leave |
| `^C` | stop a task that is still working |

`^A` means Ctrl and A. The mouse works too. Two screens have keys of their own:
[`storage`](Disk-space.md#browse-it) and [`top`](Memory.md#live-view).

## Preview mode

`detox -n` opens the same menu with every task as a dry run, then offers to run
each preview for real.

## Checklists

Anything that needs a choice shows a list that adds up what you tick:

```
 What should be cleaned?                        2 of 16 selected · 5.10 GB
 type to filter

 ▌ ● User caches              ██████████    3.90 GB  cache
   ● Package manager caches   ███·······    1.20 GB  pkg-cache
   ○ iOS device backups       ··········          ?  ios-backups · your data, think twice
```

| Command | What the list is for |
|---|---|
| `detox clean` | tick the targets |
| `detox files clean`, `files downloads --clean`, `orphans --clean` | untick what to keep |
| `detox agents disable`, `enable`, `remove` | tick the agents |

With `--yes`, `--json` or outside a terminal, no list is shown: the command line
is the only input, and a script that names no target gets an error.
