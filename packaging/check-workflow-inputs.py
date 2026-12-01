#!/usr/bin/env python3
"""Check this repository's calls to the suite's shared workflows against their declarations.

For every job in .github/workflows/*.yml that calls
storytold/craft-common-actions/.github/workflows/<file>@<ref>, the `with:` keys must be inputs that
<file> declares under `on.workflow_call.inputs` (a misspelt input is otherwise ignored without a
word, and the job silently runs with the default), the `secrets:` keys must be declared secrets, and
every required input must be passed.

The shared workflows are read from CRAFT_COMMON_ACTIONS_DIR (a local checkout) when it is set,
otherwise from raw.githubusercontent.com at the ref each call names.

    python3 packaging/check-workflow-inputs.py
"""

import glob
import os
import re
import sys
import urllib.request

import yaml

USES = re.compile(r"^storytold/craft-common-actions/\.github/workflows/([A-Za-z0-9._-]+\.ya?ml)@([A-Za-z0-9._/-]+)$")


def shared_workflow(name, ref):
    local = os.environ.get("CRAFT_COMMON_ACTIONS_DIR")
    if local:
        with open(os.path.join(local, ".github", "workflows", name), encoding="utf-8") as f:
            return f.read()
    url = f"https://raw.githubusercontent.com/storytold/craft-common-actions/{ref}/.github/workflows/{name}"
    with urllib.request.urlopen(url, timeout=30) as response:
        return response.read().decode("utf-8")


def workflow_call(text):
    doc = yaml.safe_load(text)
    # YAML 1.1 reads the bare key `on` as the boolean true.
    triggers = doc.get("on", doc.get(True)) or {}
    call = triggers.get("workflow_call") if isinstance(triggers, dict) else None
    if call is None:
        return None
    return call.get("inputs") or {}, call.get("secrets") or {}


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    errors = []
    calls = 0
    cache = {}
    for path in sorted(glob.glob(os.path.join(root, ".github", "workflows", "*.y*ml"))):
        rel = os.path.relpath(path, root)
        with open(path, encoding="utf-8") as f:
            doc = yaml.safe_load(f)
        for job_id, job in (doc.get("jobs") or {}).items():
            match = USES.match(str(job.get("uses", "")))
            if not match:
                continue
            calls += 1
            name, ref = match.groups()
            if (name, ref) not in cache:
                cache[(name, ref)] = workflow_call(shared_workflow(name, ref))
            declared = cache[(name, ref)]
            if declared is None:
                errors.append(f"{rel}: job {job_id} calls {name}, which has no workflow_call trigger")
                continue
            inputs, secrets = declared
            passed = job.get("with") or {}
            for key in passed:
                if key not in inputs:
                    errors.append(f"{rel}: job {job_id} passes `{key}`, which {name} does not declare as an input")
            for key, spec in inputs.items():
                if (spec or {}).get("required") and key not in passed:
                    errors.append(f"{rel}: job {job_id} does not pass `{key}`, which {name} requires")
            given = job.get("secrets") or {}
            if given == "inherit":
                continue
            for key in given:
                if key not in secrets:
                    errors.append(f"{rel}: job {job_id} passes secret `{key}`, which {name} does not declare")
    for error in errors:
        print(f"error: {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"workflow inputs: ok ({calls} calls to shared workflows)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
