"""Observe the host CLI in disposable storage after cargo build --locked -p anr-cli."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import zipfile


def review(root):
    data = root / "data"
    env = dict(os.environ, ANR_DATA_DIR=str(data), XDG_RUNTIME_DIR=str(root),
               XDG_DATA_HOME=str(root / "xdg"), HOME=str(root))
    env.pop("ANR_EXTERNAL_GMS_DIR", None)

    def run(*args, required=True):
        result = subprocess.run(
            ["target/debug/anr", "--json", *args], env=env, capture_output=True,
            text=True, timeout=15,
        )
        output = result.stdout.strip() or result.stderr.strip()
        print("anr", *args, "exit", result.returncode, output)
        if required:
            result.check_returncode()
        return json.loads(output)

    try:
        run("runtime", "start")
        run("runtime", "status")
        run("diag")
    finally:
        run("runtime", "stop")

    pkg = "org.example.review"
    apk = root / "fixture.apk"
    with zipfile.ZipFile(apk, "w") as archive:
        archive.writestr(
            "AndroidManifest.xml",
            f'<manifest package="{pkg}" android:versionCode="1" android:versionName="1"/>',
        )
    imported = run("app", "install", str(apk), required=False)
    if "record" not in imported:
        print("Import rejected. Cross-profile deletion could not be evaluated with this fixture.")
        return
    folder = data / "applications" / pkg
    if imported["record"]["profile_id"] != "default" or not (folder / "apk/base.apk").is_file():
        raise RuntimeError("Unexpected profile or storage layout. Refusing removal.")
    marker = folder / "data/review-marker"
    marker.write_text("disposable save")
    print("Default profile marker present before removal", marker.is_file())
    run("app", "launch", pkg, required=False)
    run("profile", "switch", "rooted")
    run("app", "list")
    run("app", "remove", pkg, required=False)
    run("profile", "switch", "default")
    run("app", "list")
    print("Default profile marker present after removal", marker.is_file())


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        review(Path(tmp))
