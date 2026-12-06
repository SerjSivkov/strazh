"""Disable selected Frigate cameras by flipping `enabled: true` to false.

Keeps the rest of the YAML byte-for-byte (comments included) and writes a
timestamped backup next to the config.
"""

import re
import shutil
import sys
import time

path = "/config/config.yml"
targets = set(sys.argv[1:])
backup = f"{path}.bak-{time.strftime('%Y%m%d%H%M%S')}"
shutil.copy2(path, backup)

lines = open(path).read().splitlines(keepends=True)
current = None
changed = []
out = []

for line in lines:
    match = re.match(r"^  ([A-Za-z0-9_]+):\s*$", line)
    if match:
        current = match.group(1)

    if current in targets and re.match(r"^    enabled:\s*true\s*$", line):
        line = line.replace("true", "false")
        changed.append(current)

    out.append(line)

open(path, "w").writelines(out)

print("backup:", backup)
print("changed:", sorted(set(changed)))
print("missing:", sorted(targets - set(changed)))
