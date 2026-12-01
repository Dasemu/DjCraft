#!/usr/bin/env bash
# DjCraft's own packaging checks, run by .github/workflows/packaging-lint.yml after the suite's
# shared lint (its extra-checks-script input). Runs anywhere with python3 and PyYAML.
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
