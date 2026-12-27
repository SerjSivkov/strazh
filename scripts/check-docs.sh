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
ACTUAL=$(find docs -maxdepth 1 -name '[0-9][0-9]-*.md' | wc -l | tr -d ' ')
CLAIMED=$(sed -n 's/.*— \([0-9][0-9]*\) документа.*/\1/p' README.md | head -1)
if [ -n "$CLAIMED" ] && [ "$ACTUAL" != "$CLAIMED" ]; then
  echo "check-docs: README claims $CLAIMED docs, found $ACTUAL" >&2
  exit 1
fi

# M24.18: CHANGELOG must have unique version headings and current version.
DUPES=$(grep -oE '^## \[[0-9]+\.[0-9]+\.[0-9]+\]' CHANGELOG.md | sort | uniq -d || true)
if [ -n "$DUPES" ]; then
  echo "check-docs: duplicate CHANGELOG version headings:" >&2
  echo "$DUPES" >&2
  exit 1
fi
if ! grep -q "^## \[${VERSION}\]" CHANGELOG.md; then
  echo "check-docs: CHANGELOG missing section for $VERSION" >&2
  exit 1
fi

# README.en.md doc count must match too.
CLAIMED_EN=$(sed -n 's/.*— \([0-9][0-9]*\) documents.*/\1/p' README.en.md | head -1)
if [ -n "$CLAIMED_EN" ] && [ "$ACTUAL" != "$CLAIMED_EN" ]; then
  echo "check-docs: README.en.md claims $CLAIMED_EN docs, found $ACTUAL" >&2
  exit 1
fi

# Current version must be mentioned in TODO.md heading and parity table.
if ! grep -q "${VERSION}" TODO.md; then
  echo "check-docs: TODO.md heading does not mention $VERSION" >&2
  exit 1
fi
if ! grep -q "${VERSION}" docs/60-frigate-parity.md; then
  echo "check-docs: docs/60-frigate-parity.md does not mention $VERSION" >&2
  exit 1
fi

# All local markdown links in docs/ must resolve.
BROKEN=""
while IFS= read -r f; do
  while IFS= read -r link; do
    [ -z "$link" ] && continue
    case "$link" in http*|'#'*|mailto:*) continue ;; esac
    target="${link%%#*}"
    [ -e "docs/$target" ] || BROKEN="$BROKEN$f -> $link
"
  done <<EOF
$(grep -oE '\]\(([^)]+)\)' "$f" | sed -E 's/^\]\((.*)\)$/\1/' || true)
EOF
done < <(find docs -maxdepth 1 -name '[0-9][0-9]-*.md' | sort)
if [ -n "$BROKEN" ]; then
  echo "check-docs: broken local links:" >&2
  printf "%b" "$BROKEN" >&2
  exit 1
fi

# M25.19: UI cache version and SW cache name must match Cargo.toml.
CACHE="strazh-shell-v${VERSION//./-}"
if ! grep -q "?v=${VERSION}" ui/index.html || ! grep -q "?v=${VERSION}" ui/sw.js; then
  echo "check-docs: stale ?v= in ui/index.html or ui/sw.js (expected $VERSION); run scripts/sync-asset-version.sh" >&2
  exit 1
fi
if ! grep -q "const CACHE = '${CACHE}';" ui/sw.js; then
  echo "check-docs: ui/sw.js CACHE is stale (expected $CACHE); run scripts/sync-asset-version.sh" >&2
  exit 1
fi
if ! grep -q "channel = \"1.96\"" rust-toolchain.toml || ! grep -q 'RUST_VERSION=1\.96' docker/Dockerfile; then
  echo "check-docs: Rust toolchain mismatch (rust-toolchain.toml / docker/Dockerfile)" >&2
  exit 1
fi
# During release preparation (CHECK_RELEASE_TAG=1) ensure the tag does not exist yet.
if [ "${CHECK_RELEASE_TAG:-0}" = "1" ] && git rev-parse --verify "refs/tags/v${VERSION}" >/dev/null 2>&1; then
  echo "check-docs: git tag v${VERSION} already exists; bump Cargo.toml version" >&2
  exit 1
fi

echo "check-docs: OK (version $VERSION, docs $ACTUAL, cache $CACHE)"
