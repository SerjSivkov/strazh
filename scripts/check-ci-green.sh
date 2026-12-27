#!/usr/bin/env bash
# Mandatory release gate: HEAD must have green `ci` and `ui-smoke` workflows.
# Uses GitHub API when available; falls back to the public Actions page.
# Both paths verify the run belongs to HEAD's commit SHA.
set -euo pipefail
cd "$(dirname "$0")/.."
SHA="$(git rev-parse HEAD)"
SHORT="${SHA:0:7}"
echo "check-ci-green: checking HEAD $SHA"
API="$(curl -fsS 'https://api.github.com/repos/SerjSivkov/strazh/actions/runs?per_page=30' 2>/dev/null || true)"
PAGE=""
if [ -z "$API" ]; then
  PAGE="$(curl -fsS 'https://github.com/SerjSivkov/strazh/actions')"
fi

printf '%s\n%s\n%s\n%s' "$SHA" "$SHORT" "$API" "$PAGE" | python3 -c '
import json, re, sys
lines = sys.stdin.read().split("\n", 3)
sha, short, api, page = lines[0], lines[1], lines[2], lines[3]
for wf in ("ci", "ui-smoke"):
    status = conclusion = run_id = None
    if api:
        try:
            data = json.loads(api)
            found = [r for r in data.get("workflow_runs", [])
                     if r.get("head_sha") == sha and r.get("name") == wf]
            if found:
                run = found[0]
                run_id = run["id"]
                status = run["status"].upper()
                conclusion = (run.get("conclusion") or "").upper()
        except (ValueError, KeyError):
            pass
    if status is None:
        # Actions page embeds run JSON with the short commit SHA in the
        # description; match that SHA explicitly so older runs cannot pass.
        for m in re.finditer(r"/SerjSivkov/strazh/actions/runs/(\d+)\"", page):
            seg = page[m.start():m.start() + 1600]
            w = re.search(r"\"workflowName\":\"([^\"]+)\"", seg)
            c = re.search(r"\"linkText\":\"([0-9a-f]{7})\"", seg)
            st = re.search(r"\"status\":\"([^\"]+)\",\"conclusion\":\"?([^\",}]*)", seg)
            if w and c and w.group(1) == wf and c.group(1) == short:
                run_id = m.group(1)
                status = st.group(1).upper() if st else "IN_PROGRESS"
                conclusion = st.group(2) if st else ""
                break
    if status is None:
        print("FAIL no %s run found for commit %s" % (wf, short))
        sys.exit(1)
    status = status.replace("WORKFLOW_RUN_STATUS_", "")
    conclusion = conclusion.replace("WORKFLOW_RUN_CONCLUSION_", "")
    ok = status == "COMPLETED" and conclusion == "SUCCESS"
    print(("OK  " if ok else "FAIL") + " %s run %s %s %s" % (wf, run_id, status, conclusion))
    if not ok:
        sys.exit(1)
'
