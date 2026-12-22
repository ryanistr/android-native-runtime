#!/usr/bin/env python3
"""Deterministically repack prepared system/vendor trees into ANR ext4 images.

The input is a staged root tree (system/ and vendor/) plus base
fs_config/file_contexts metadata; gen_fs-config and gen_file-contexts extend
that metadata to cover new tree entries before make_ext4fs packs each
partition. Outputs are new files in a fresh directory; existing generations
are never overwritten.
"""
import argparse
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

ARCH = "x86_64"
SIZES = {"system": 3221225472, "vendor": 805306368}
LABELS = {"system": "/", "vendor": "/vendor"}

def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def tree_digest(root):
    """Hash a partition tree by path, metadata, links and file contents."""
    digest = hashlib.sha256()
    counts = {"files": 0, "directories": 0, "symlinks": 0, "other": 0,
              "bytes": 0}
    unreadable = []

    def walk(directory, prefix):
        try:
            entries = sorted(os.scandir(directory), key=lambda entry: entry.name)
        except PermissionError:
            rel = prefix or "."
            unreadable.append(rel)
            digest.update(f"u {rel}\n".encode())
            return
        for entry in entries:
            rel = f"{prefix}/{entry.name}" if prefix else entry.name
            info = entry.stat(follow_symlinks=False)
            mode = stat.S_IMODE(info.st_mode)
            header = f"{rel}\0{mode:o}\0{info.st_uid}\0{info.st_gid}\0"
            if stat.S_ISDIR(info.st_mode):
                counts["directories"] += 1
                digest.update(f"d\0{header}\n".encode())
                walk(entry.path, rel)
            elif stat.S_ISLNK(info.st_mode):
                counts["symlinks"] += 1
                target = os.readlink(entry.path)
                digest.update(f"l\0{header}{target}\n".encode())
            elif stat.S_ISREG(info.st_mode):
                counts["files"] += 1
                counts["bytes"] += info.st_size
                digest.update(f"f\0{header}{info.st_size}\0".encode())
                try:
                    with open(entry.path, "rb") as handle:
                        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
                            digest.update(chunk)
                except PermissionError:
                    unreadable.append(rel)
                    digest.update(b"\0unreadable")
                digest.update(b"\n")
            else:
                counts["other"] += 1
                digest.update(f"o\0{header}{info.st_rdev}\n".encode())

    walk(root, "")
    return digest.hexdigest(), counts, unreadable


def run(command, allowed=(0,)):
    print("+", " ".join(str(part) for part in command), file=sys.stderr)
    result = subprocess.run([str(part) for part in command])
    if result.returncode not in allowed:
        raise SystemExit(f"command failed with {result.returncode}: {command[0]}")


def normalize_superblock_times(image):
    """Zero s_wtime/s_lastcheck so e2fsck's current timestamp does not leak."""
    with open(image, "r+b") as handle:
        for offset in (0x430, 0x440):
            handle.seek(offset)
            handle.write(b"\0\0\0\0")


def tree_unreadable(tree):
    """True when the current uid cannot read every partition tree entry."""
    if os.geteuid() == 0:
        return False
    stack = [tree / "system", tree / "vendor"]
    while stack:
        directory = stack.pop()
        if not os.access(directory, os.R_OK | os.X_OK):
            return True
        for entry in os.scandir(directory):
            if entry.is_dir(follow_symlinks=False):
                stack.append(Path(entry.path))
            elif entry.is_file(follow_symlinks=False):
                if not os.access(entry.path, os.R_OK):
                    return True
    return False


def subid_ranges(path, uid):
    ranges = []
    try:
        lines = Path(path).read_text().splitlines()
    except OSError as error:
        raise SystemExit(f"cannot read {path}: {error}")
    for line in lines:
        fields = line.split(":")
        if len(fields) == 3 and fields[0] == uid:
            ranges.append((int(fields[1]), int(fields[2])))
    return ranges


def reexec_in_userns(tree):
    """Map host uid to namespace root and Android uids into the namespace.

    Prepared Android trees contain files owned by Android uids (for example
    101036) that a host user cannot read without capabilities over those uids.
    Mapping the user's subordinate id range lets root inside the namespace
    override permissions over every mapped Android uid.
    """
    if os.environ.get("ANR_IMAGE_BUILDER_USERNS"):
        raise SystemExit("partition tree is still unreadable inside the user namespace")
    if shutil.which("unshare") is None:
        raise SystemExit("unshare is required to read Android-owned tree files")
    uid = os.getuid()
    gid = os.getgid()
    user = os.environ.get("USER") or os.popen("id -un").read().strip()
    user_ranges = subid_ranges("/etc/subuid", user)
    group_ranges = subid_ranges("/etc/subgid", user)
    if not user_ranges or not group_ranges:
        raise SystemExit(
            "tree contains unreadable Android-owned files and the host user "
            "has no subordinate uid/gid ranges in /etc/subuid and /etc/subgid")
    command = [
        "unshare", "--user",
        f"--map-users=0:{uid}:1",
        f"--map-groups=0:{gid}:1",
    ]
    for start, count in user_ranges:
        command.append(f"--map-users={start}:{start}:{count}")
    for start, count in group_ranges:
        command.append(f"--map-groups={start}:{start}:{count}")
    command.extend([sys.executable, os.path.abspath(__file__), *sys.argv[1:]])
    env = os.environ.copy()
    env["ANR_IMAGE_BUILDER_USERNS"] = "1"
    print("+ re-executing in user namespace for Android-owned tree files",
          file=sys.stderr)
    os.execvpe(command[0], command, env)


def resolve_tool(tools, name):
    if tools is not None:
        candidate = tools / name
        if not candidate.is_file() or not os.access(candidate, os.X_OK):
            raise SystemExit(f"missing tool: {candidate}")
        return candidate
    found = shutil.which(name)
    if not found:
        raise SystemExit(f"missing tool on PATH: {name} (or pass --tools)")
    return Path(found)


def prepare_configs(args, stage, tools, tree):
    config_root = stage / "config"
    recorded = {}
    seed = (Path(args.config_root).resolve() if args.config_root
            else tree / "config")
    gen_fs = tools["gen_fs_config"]
    gen_ctx = tools["gen_file_contexts"]
    root_context = {
        "system": "/system/ u:object_r:rootfs:s0",
        "vendor": "/vendor(/.*)? u:object_r:vendor_file:s0",
    }
    for partition in ("system", "vendor"):
        part_dir = config_root / partition
        part_dir.mkdir(parents=True)
        fs_config = part_dir / f"{partition}_fs_config"
        file_contexts = part_dir / f"{partition}_file_contexts"
        source = seed / partition
        supplied_fs = source / f"{partition}_fs_config"
        supplied_ctx = source / f"{partition}_file_contexts"
        for required in (supplied_fs, supplied_ctx):
            if not required.is_file():
                raise SystemExit(
                    f"missing base config: {required} (pass --config-root)")
        shutil.copyfile(supplied_fs, fs_config)
        shutil.copyfile(supplied_ctx, file_contexts)
        # The generators append metadata for new tree entries to the base
        # config; they cannot synthesize root context rules from scratch.
        run([gen_fs, "-t", args.threads, "-p", tree / partition,
             "-c", fs_config, "-q"])
        run([gen_ctx, "-t", args.threads, "-a",
             "--vbin", "vendor_qti_init_shell_exec",
             "--sbin", "system_file", "-f", "ext4",
             "-p", tree / partition, "-c", file_contexts, "-q"])
        if root_context[partition] not in file_contexts.read_text().splitlines():
            raise SystemExit(
                f"base file_contexts for {partition} lacks root rule: "
                f"{root_context[partition]}")
        recorded[partition] = {
            "source": "base+generated",
            "base": str(source),
            "fs_config_sha256": sha256_file(fs_config),
            "file_contexts_sha256": sha256_file(file_contexts),
        }
    return config_root, recorded


def build(args):
    out = Path(args.out).resolve()
    if out.exists() or out.is_symlink():
        raise SystemExit(f"output path already exists: {out}")
    tree = Path(args.tree).resolve()
    for partition in ("system", "vendor"):
        if not (tree / partition).is_dir():
            raise SystemExit(f"missing partition tree: {tree / partition}")
    if tree_unreadable(tree):
        reexec_in_userns(tree)
    sizes = {"system": args.system_size, "vendor": args.vendor_size}
    for partition, size in sizes.items():
        if size <= 0 or size % 4096:
            raise SystemExit(f"invalid {partition} size: {size}")

    tools = {}
    if args.tools is not None:
        tools_dir = Path(args.tools).resolve()
        tools = {
            "make_ext4fs": resolve_tool(tools_dir, "make_ext4fs"),
            "gen_fs_config": resolve_tool(tools_dir, "gen_fs-config"),
            "gen_file_contexts": resolve_tool(tools_dir, "gen_file-contexts"),
        }
    else:
        tools = {
            "make_ext4fs": resolve_tool(None, "make_ext4fs"),
            "gen_fs_config": resolve_tool(None, "gen_fs-config"),
            "gen_file_contexts": resolve_tool(None, "gen-file-contexts"),
        }
    e2fsck = resolve_tool(None, "e2fsck")

    out.parent.mkdir(parents=True, exist_ok=True)
    if out.parent == out:
        raise SystemExit("invalid output directory")
    stage = Path(tempfile.mkdtemp(prefix=f".{out.name}.tmp.", dir=out.parent))
    try:
        config_root, config_info = prepare_configs(args, stage, tools, tree)
        image_info = {}
        trees = {}
        for partition in ("system", "vendor"):
            image = stage / f"{partition}.img"
            fs_config = config_root / partition / f"{partition}_fs_config"
            file_contexts = config_root / partition / f"{partition}_file_contexts"
            run([
                tools["make_ext4fs"], "-J", "-T", "-1",
                "-S", file_contexts, "-C", fs_config,
                "-l", sizes[partition], "-L", LABELS[partition],
                "-a", f"/{partition}", image, tree / partition,
            ])
            run([e2fsck, "-fy", image], allowed=(0, 1))
            normalize_superblock_times(image)
            run([e2fsck, "-fn", image])
            digest = sha256_file(image)
            image_info[partition] = {
                "size": image.stat().st_size,
                "sha256": digest,
                "label": LABELS[partition],
            }
            tree_digest_value, counts, unreadable = tree_digest(tree / partition)
            trees[partition] = {
                "digest": tree_digest_value,
                "counts": counts,
                "unreadable": unreadable,
            }

        manifest = {
            "format": 1,
            "arch": ARCH,
            "system_sha256": image_info["system"]["sha256"],
            "vendor_sha256": image_info["vendor"]["sha256"],
        }
        manifest_bytes = json.dumps(manifest, separators=(",", ":")).encode()
        (stage / "manifest.json").write_bytes(manifest_bytes)
        manifest_digest = hashlib.sha256(manifest_bytes).hexdigest()

        build_record = {
            "schema": 1,
            "arch": ARCH,
            "fs_format": "ext4",
            "images": image_info,
            "manifest_sha256": manifest_digest,
            "config": config_info,
            "tools": {
                name: {"name": path.name, "sha256": sha256_file(path)}
                for name, path in sorted(tools.items())
            },
            "e2fsck_sha256": sha256_file(e2fsck),
            "trees": trees,
        }
        (stage / "build.json").write_text(
            json.dumps(build_record, indent=2, sort_keys=True) + "\n")
        sums = []
        for name in ("system.img", "vendor.img", "manifest.json", "build.json"):
            sums.append(f"{sha256_file(stage / name)}  {name}\n")
        (stage / "SHA256SUMS").write_text("".join(sums))
        os.rename(stage, out)
    except BaseException:
        shutil.rmtree(stage, ignore_errors=True)
        raise
    print(f"built generation {manifest_digest} in {out}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", required=True,
                        help="directory containing system/ and vendor/ trees")
    parser.add_argument("--out", required=True,
                        help="new output directory for the image generation")
    parser.add_argument("--config-root", default=None,
                        help="base config/{system,vendor}/{part}_* metadata "
                             "(default: <tree>/config); generators append "
                             "entries for new tree files")
    parser.add_argument("--tools", default=os.environ.get("ROMTOOLS_BIN"),
                        help="directory with make_ext4fs, gen_fs-config, "
                             "gen_file-contexts (or set ROMTOOLS_BIN)")
    parser.add_argument("--threads", default="4")
    parser.add_argument("--system-size", type=int, default=SIZES["system"])
    parser.add_argument("--vendor-size", type=int, default=SIZES["vendor"])
    args = parser.parse_args()
    build(args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
