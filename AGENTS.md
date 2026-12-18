# Contributor guidance

Keep source code and tests free of comments and explanatory prose.
Use types, named functions and tests to encode behavior. Write rationale in
Markdown under `docs/`. Prefer safe Rust. Only required Rust safety contracts
may appear in source. Keep unsafe code forbidden in the portable core.

Run `cargo fmt --all --check`, `cargo clippy --workspace --locked --all-targets -- -D warnings`
and `cargo test --workspace --locked`. Check workflow changes with
`actionlint` and `zizmor --offline .`.

Keep machine-specific paths, VM images, credentials, pairing material and
personal host information out of this repository. Use synthetic test inputs.
Keep build profiles under operator control. Never accept arbitrary shell
commands from a client.
