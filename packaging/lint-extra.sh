#!/usr/bin/env bash
# DjCraft's own packaging checks, run by .github/workflows/packaging-lint.yml (job lint).
# Runs anywhere with python3 and PyYAML.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# Every `with:` and `secrets:` key passed to a shared workflow is one it declares.
python3 "$ROOT/packaging/check-workflow-inputs.py"

# The Windows installer's identity is DjCraft's own: install-policy.json records the UpgradeCode
# the .wxs declares (the shared policy check compares the compiled MSI with the JSON).
python3 - "$ROOT" <<'PY'
import json, re, sys
root = sys.argv[1]
policy = json.load(open(f"{root}/packaging/windows/install-policy.json", encoding="utf-8"))
wxs = open(f"{root}/packaging/windows/djcraft.wxs", encoding="utf-8").read()
code = re.search(r'UpgradeCode="([0-9A-F-]{36})"', wxs)
if not code or code.group(1) != policy["upgradeCode"]:
    sys.exit("error: djcraft.wxs and install-policy.json disagree on the UpgradeCode")
print("windows installer identity: ok")
PY

# New installs go to FerroApps\DjCraft (per user under Programs, per machine under Program Files).
python3 - "$ROOT" <<'PY'
import re, sys
root = sys.argv[1]
wxs = open(f"{root}/packaging/windows/djcraft.wxs", encoding="utf-8").read()
wxi = open(f"{root}/packaging/windows/install-policy.wxi", encoding="utf-8").read()
if not re.search(r'<Directory Id="CraftSuiteFolder" Name="FerroApps">\s*<Directory Id="INSTALLFOLDER" Name="DjCraft"', wxs):
    sys.exit("error: djcraft.wxs must install into FerroApps\\DjCraft")
defaults = re.findall(r'Id="INSTALLFOLDER" Action="CraftDefault\w+" Value="([^"]+)"', wxi)
if not defaults or any(not v.endswith("\\FerroApps\\DjCraft\\") for v in defaults):
    sys.exit(f"error: install-policy.wxi default folders must end in FerroApps\\DjCraft: {defaults}")
print(f"windows install folder: ok ({len(defaults)} defaults)")
PY
