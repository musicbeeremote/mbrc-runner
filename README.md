# mbrc-runner

Plan which committed source files a Windows build VM needs. The first intended
project is the [MusicBee Remote plugin](https://github.com/musicbeeremote/mbrc-plugin).

This early CLI reads local Git objects and prints a JSON plan. It does not
connect to a VM, send files, execute builds or change your checkout.

## Try it

Install Git and Rust through rustup. Run from this repository with a local
checkout containing the commits of interest.

```sh
cargo build --locked
cargo run --locked -- plan ../mbrc-plugin
cargo run --locked -- plan ../mbrc-plugin HEAD --from HEAD~1
```

The syntax is `mbrc-runner plan <repository> [target] [--from <base>]`.
The target defaults to HEAD. Omit the base to request a full snapshot.
Use the commit last synchronized successfully as the base for a delta.

## Read the plan

Each successful command emits one JSON object. A failed command exits
nonzero and reports the error on standard error.

| Field | Meaning |
| --- | --- |
| `version` | Output format version, currently 1 |
| `base`, `target` | Resolved Git commit IDs. A full snapshot has a null base. |
| `write` | Sorted path map with blob ID (`oid`), byte count and executable flag |
| `remove` | Sorted paths present only in the base |
| `write_bytes` | Sum of written blob sizes before compression or deduplication |

The planner includes mode changes. It represents renames as removals and writes.
It uses Git blob contents, so checkout filters, Git LFS downloads, staged edits,
uncommitted edits and untracked files are excluded. Both snapshots must contain
only regular files with UTF-8 paths. Submodules and symlinks fail the plan.

Inspect plans before sharing them. Paths may reveal private information.
A plan is a description of Git trees. It does not validate destination paths
or authorize writes on Windows.

## Contributing

See the [roadmap](docs/roadmap.md) and [contributor checks](AGENTS.md).
Use synthetic repositories for tests. Keep private machine settings and
artifacts outside this repository.

Released under the [MIT license](LICENSE).
