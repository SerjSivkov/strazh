#!/usr/bin/env bash
# M25.19: синхронизация ?v= в ui/index.html и ui/sw.js с Cargo.toml version.
set -euo pipefail
cd "$(dirname "$0")/.."
V="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
CACHE="strazh-shell-v${V//./-}"
python3 - "$V" "$CACHE" <<'PY'
import re, sys
v, cache = sys.argv[1], sys.argv[2]
p = 'ui/index.html'
s = open(p).read()
s = re.sub(r'\?v=[0-9]+\.[0-9]+\.[0-9]+', '?v=' + v, s)
open(p, 'w').write(s)
p = 'ui/sw.js'
s = open(p).read()
s = re.sub(r"const CACHE = 'strazh-shell-v[^']*';", f"const CACHE = '{cache}';", s)
s = re.sub(r'\?v=[0-9]+\.[0-9]+\.[0-9]+', '?v=' + v, s)
open(p, 'w').write(s)
PY
echo "sync-asset-version: $V / $CACHE"
