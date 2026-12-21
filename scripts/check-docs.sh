#!/usr/bin/env bash
# P2: docs consistency checks for CI. Fails on stale version examples and
# wrong doc counts in README.
set -euo pipefail

cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)
if [ -z "$VERSION" ]; then
  echo "check-docs: cannot read version from Cargo.toml" >&2
  exit 1
fi

# Every /api/version example in docs must use the current version.
STALE=$(grep -rn '"version":"0\.' docs/ README.md README.en.md 2>/dev/null \
  | grep -v "$VERSION" || true)
if [ -n "$STALE" ]; then
  echo "check-docs: stale /api/version examples (expected $VERSION):" >&2
  echo "$STALE" >&2
  exit 1
fi

# README doc count must match the actual number of numbered markdown docs.
ACTUAL=$(ls docs/[0-9][0-9]-*.md 2>/dev/null | wc -l | tr -d ' ')
CLAIMED=$(sed -n 's/.*— \([0-9][0-9]*\) документа.*/\1/p' README.md | head -1)
if [ -n "$CLAIMED" ] && [ "$ACTUAL" != "$CLAIMED" ]; then
  echo "check-docs: README claims $CLAIMED docs, found $ACTUAL" >&2
  exit 1
fi

echo "check-docs: OK (version $VERSION, docs $ACTUAL)"
