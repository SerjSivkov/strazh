# Contributing to Strazh

Thanks for taking an interest in Strazh! Bug reports, benchmarks, docs and
code are all welcome.

## Before you start

- Read [README.md](README.md) and [architecture/README.md](architecture/README.md).
- For non-trivial changes (new dependencies, storage format, API, process
  model), open an ADR first — see the ADR template in `architecture/README.md`.
- Pick an item from [TODO.md](TODO.md) or open an issue describing the change.

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all
```

With optional inference backends:

```bash
cargo clippy --all-targets --features openvino,ort-dynamic -- -D warnings
cargo test --all --features openvino,ort-dynamic
```

The project uses `rust-toolchain.toml`; the CI runs fmt/clippy/test on
`ubuntu-latest` for every push and PR.

## Commit conventions

One logical change per commit with a meaningful message, e.g.:

- `feat(lpr): add plate clustering`
- `fix(ui): show full snapshot in event cards`
- `docs: update Docker quickstart`

Scope in parentheses is optional but appreciated (`capture`, `motion`,
`detect`, `events`, `api`, `ui`, `lpr`, `audio`, `docs`, `ci`).

## Testing and benchmarks

- Unit tests live next to the code; API contract tests are in
  `crates/strazh-api/tests/`.
- Load checks must run on a host with real cameras. Never commit credentials,
  `.env` files, model binaries or recordings.
- If you change a hot path, include before/after CPU or latency numbers and a
  link to the relevant `docs/` file.

## Docs

- Implementation notes and benchmarks → `docs/` (next free number).
- Architecture decisions → `architecture/adr-XXXX-*.md` + index entry.
- Update `CHANGELOG.md` under `[Unreleased]`.

## Pull requests

- Keep the diff focused; explain the motivation and the tests you ran.
- Link the issue or TODO item.
- Do not include secrets, personal hostnames or production IPs.
