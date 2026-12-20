#!/usr/bin/env python3
"""Conservative, read-only reachability check on AOSP module-info.json."""
import argparse
from collections import deque
import json
from pathlib import Path

# Build dependencies may overestimate the runtime closure. Dynamic bindings
# (including intents, Binder, properties and dlopen) may be missing entirely.
EDGES = ("required", "runtime_dependencies", "shared_libs", "system_shared_libs",
         "dependencies", "static_libs")


def review(modules, retain, candidates):
    if not isinstance(modules, dict) or not retain or not candidates:
        raise ValueError("expected module index, retained roots and removal candidates")
    parents = dict.fromkeys(sorted(set(retain)))
    queue = deque(parents)
    missing = set(candidates).difference(modules)
    while queue:
        name = queue.popleft()
        if name not in modules:
            missing.add(name)
            continue
        info = modules[name]
        if not isinstance(info, dict) or not info:
            raise ValueError(f"missing metadata for {name}")
        for field in EDGES:
            deps = info.get(field, [])
            if not isinstance(deps, list) or any(not isinstance(d, str) or not d for d in deps):
                raise ValueError(f"invalid {field} on {name}")
            for dep in sorted(deps):
                if dep not in parents:
                    parents[dep] = name
                    queue.append(dep)
    paths = {}
    for candidate in sorted(set(candidates).intersection(parents)):
        chain = [candidate]
        while parents[chain[-1]] is not None:
            chain.append(parents[chain[-1]])
        paths[candidate] = chain[::-1]
    return {"reachable_candidates": paths, "unresolved": sorted(missing),
            "unproven_candidates": sorted(set(candidates).difference(paths, missing)),
            "live_validation_required": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("index", type=Path)
    parser.add_argument("--keep", action="append", required=True)
    parser.add_argument("--candidate", action="append", required=True)
    args = parser.parse_args()
    try:
        with args.index.open() as file:
            report = review(json.load(file), args.keep, args.candidate)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(json.dumps(report, indent=2))
    return int(bool(report["reachable_candidates"] or report["unresolved"]))


if __name__ == "__main__":
    raise SystemExit(main())
