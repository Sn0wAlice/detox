# Build residue

`detox files dev` looks for directories the toolchain knows how to rebuild
— `target`, `node_modules`, `.gradle`, `vendor`… — and only reports those that
have not moved for a while.

```bash
detox files dev                          # untouched for 7 days
detox files dev --older-than 30          # only the really dormant ones
detox files dev --lang rust node         # one ecosystem in particular
detox files clean --older-than 30        # untick what to keep, then confirm
detox files clean --path ~/dev -n        # dry run on a specific directory
```

```
Build residue in ~ — untouched for 10 day(s) (58 directories, 106.40 GB)
    26.17 GB  target           ~/dev/api                               rust · 12d
    16.35 GB  target           ~/dev/site                              rust · 11d
     8.48 GB  target           ~/dev/tools                              rust · 12d
```

## How a directory is recognised

**Never by its name alone.** A `target` is only picked up when it sits next to a
`Cargo.toml` (or a `pom.xml`), a `build` only when the matching project file is
there, and a CMake `build` only when it actually contains a `CMakeCache.txt`. A
lone `target` with no manifest is left alone.

| Language | Marker | Directories | Clean command |
|---|---|---|---|
| `rust` | `Cargo.toml` | `target` | `cargo clean --offline` |
| `node` | `package.json` | `node_modules`, `.next`, `.nuxt`, `.turbo`, `.parcel-cache`, `.svelte-kit`, `.angular`, `.astro` | — |
| `python` | `pyproject.toml`, `setup.py`, `requirements.txt`, `Pipfile` | `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.tox` | — |
| `gradle` | `build.gradle(.kts)`, `settings.gradle` | `build`, `.gradle` | `./gradlew clean --offline` |
| `maven` | `pom.xml` | `target` | `mvn -o -q clean` |
| `swift` | `Package.swift` | `.build` | `swift package reset` |
| `dotnet` | `*.csproj`, `*.fsproj`, `*.vbproj`, `*.sln` | `bin`, `obj` | `dotnet clean` |
| `php` | `composer.json` | `vendor` | — |
| `elixir` | `mix.exs` | `_build`, `deps` | `mix clean --deps` |
| `dart` | `pubspec.yaml` | `build`, `.dart_tool` | `flutter clean` |
| `zig` | `build.zig` | `zig-cache`, `.zig-cache`, `zig-out` | — |
| `go` | `go.mod` | `vendor` | — |
| `cmake` | `CMakeLists.txt` + `CMakeCache.txt` | `build`, `cmake-build-debug`, `cmake-build-release` | `cmake --build <dir> --target clean` |

- **Age** is the time since the directory *or its top-level content* last
  changed: a `target` you compiled into this morning is never offered, however
  old the project is.
- Python virtualenvs (`.venv`), Docker volumes and hand-written `dist`
  directories are **not** touched: too ambiguous.
- The walk never descends into a directory already identified as regenerable,
  nor into hidden directories, `Library`, `Applications`, `Pictures`, `Movies`.

## Removal, or the language's own tool?

By default, `files clean` **hands over to the language's tool** where one
exists (`cargo clean`, `dotnet clean`…). Where there is none — `npm`,
`composer`, `pip` — removing the directory *is* the official method: `npm ci`
puts `node_modules` back.

`--raw` skips the tools and removes the directories directly, which is faster
(a `gradlew clean` boots a JVM):

```bash
detox files clean --raw --older-than 30
```

- The tool is only used when it is **installed** (`gradlew` is looked up in the
  project, everything else in `PATH`); otherwise the directory is removed, with
  no failure and no question.
- Commands run **offline** (`--offline`, `-o`) and non-interactively: a cleanup
  must never trigger a dependency download.
- When the tool leaves things behind — `mix clean` keeps the `deps/` sources,
  `dotnet clean` only removes what MSBuild tracked, CMake's `clean` keeps its
  cache — the directory is removed afterwards and the line says
  `then removed the leftovers`.

## Trim instead of removing

`detox clean code` keeps the build folders and removes only what is stale in
them. See [Cleaning](Cleaning.md).
