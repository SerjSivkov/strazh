## Summary

Describe the change and why it is needed.

## Checklist

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test --all`
- [ ] Docs updated (`docs/` / `CHANGELOG.md`) if behaviour changed
- [ ] ADR added if architecture/API/storage changed
- [ ] No secrets, credentials, personal hostnames or production IPs in the diff
- [ ] Benchmarks included for hot-path changes

## Related

Link the issue or TODO item, e.g. `Closes #123`.
