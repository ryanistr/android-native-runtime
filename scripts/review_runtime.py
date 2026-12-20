"""Check the first local runtime gate. Never redirect to another runtime."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

binary = Path(__file__).resolve().parents[1] / "target/debug/anr"
with tempfile.TemporaryDirectory() as temp:
    env = dict(os.environ, ANR_DATA_DIR=temp, XDG_RUNTIME_DIR=temp)
    for operation in ("status", "start"):
        result = subprocess.run([binary, "--json", "runtime", operation],
                                env=env, capture_output=True, text=True, timeout=30)
        payload = json.loads(result.stderr if result.returncode else result.stdout)
        print(json.dumps(dict(operation=operation, exit_code=result.returncode, result=payload)))
        if result.returncode:
            raise SystemExit(result.returncode)
        if payload.get("scope") != "local_android":
            raise SystemExit("Unexpected service scope")
    raise SystemExit("Startup returned success. Verify owned init and live framework services before accepting.")
