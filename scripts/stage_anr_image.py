#!/usr/bin/env python3
"""Stage a fresh clean-room ANR tree from open AOSP/LineageOS base images.

The recipe extracts the supplied VANILLA system and MAINLINE vendor raw ext4
images into a new directory, applies the ANR boot contract, installs embedded
root/allocator artifacts and a caller-supplied native bridge overlay, records
provenance and hashes, and writes staging.json. It never modifies inputs or
existing generations. The resulting tree is packed by build_anr_image.py.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_IMAGE_CONTRACT = REPO_ROOT / "scripts/image_contract.json"
FIXED_MTIME = 1704067200
OVERLAY_REQUIRED = (
    "lib64/libndk_translation.so",
    "lib64/libndk_translation_exec_region.so",
    "bin/ndk_translation_program_runner_binfmt_misc_arm64",
    "bin/arm64/linker64",
    "bin/arm64/app_process64",
    "etc/init/ndk_translation.rc",
    "etc/binfmt_misc/arm64_exe",
    "etc/binfmt_misc/arm64_dyn",
    "etc/binfmt_misc/arm_exe",
    "etc/binfmt_misc/arm_dyn",
    "etc/ld.config.arm64.txt",
    "etc/cpuinfo.arm64.txt",
)
GMS_MARKERS = (
    "com.google.android.gms",
    "com.android.vending",
    "Phonesky",
    "GmsCore",
    "GoogleServicesFramework",
)
APP_DIRS = (
    "app",
    "priv-app",
    "product/app",
    "product/priv-app",
    "system_ext/app",
    "system_ext/priv-app",
)
# Conservative F-60 removals: stock media/launcher/wallpaper/printing/telephony
# apps and boot animation assets. Core framework, SystemUI, permission dialog
# host, Settings, WebView, networking and package/app storage stay intact.
TRIM_COMPONENTS = (
    "app/BasicDreams",
    "app/BookmarkProvider",
    "app/CameraExtensionsProxy",
    "app/CompanionDeviceManager",
    "app/EasterEgg",
    "app/NfcNci",
    "app/PrintRecommendationService",
    "app/PrintSpooler",
    "app/SecureElement",
    "app/SimAppDialog",
    "app/WallpaperBackup",
    "priv-app/BlockedNumberProvider",
    "priv-app/BuiltInPrintService",
    "priv-app/LiveWallpapersPicker",
    "priv-app/MmsService",
    "priv-app/MtpService",
    "priv-app/SoundPicker",
    "priv-app/Telecom",
    "priv-app/TelephonyProvider",
    "priv-app/TeleService",
    "product/app/Aperture",
    "product/app/ApertureLensLauncher",
    "product/app/Backgrounds",
    "product/app/DeskClock",
    "product/app/Etar",
    "product/app/ExactCalculator",
    "product/app/Gallery2",
    "product/app/Jelly",
    "product/app/LocalContactsBackup",
    "product/app/PhotoTable",
    "product/app/Recorder",
    "product/app/ThemesStub",
    "product/priv-app/Contacts",
    "product/priv-app/Eleven",
    "product/priv-app/OneTimeInitializer",
    "system_ext/app/Profiles",
    "system_ext/app/WAPPushManager",
    "system_ext/priv-app/EmergencyInfo",
    "system_ext/priv-app/LineageParts",
    "system_ext/priv-app/QuickAccessWallet",
    "system_ext/priv-app/Seedvault",
    "system_ext/priv-app/ThemePicker",
    "system_ext/priv-app/TrebuchetQuickStep",
    "system_ext/priv-app/WaydroidUpdater",
)
TRIM_BOOT_ANIMATION = (
    "product/media/bootanimation.zip",
    "product/media/bootanimation-dark.zip",
)
BUILD_PROP_MARKER = "# ANR product staging additions"
WAYDROID_PROPS = """\
ro.hardware.gralloc=minigbm_gbm_mesa
ro.hardware.egl=mesa
ro.hardware.vulkan=radeon
ro.opengles.version=196610
ro.hwui.use_vulkan=false
debug.stagefright.ccodec=0
ro.sf.lcd_density=160
sys.use_memfd=true
ro.surface_flinger.default_composition_pixel_format=5
waydroid.stub_sensors_hal=1
persist.waydroid.multi_windows=false
persist.waydroid.width=1280
persist.waydroid.height=800
"""
BUILD_PROP_STRIP = (
    "ro.dalvik.vm.native.bridge=",
    "ro.enable.native.bridge.exec=",
    "ro.dalvik.vm.isa.arm=",
    "ro.dalvik.vm.isa.arm64=",
    "ro.system.product.cpu.abilist=",
    "ro.system.product.cpu.abilist32=",
    "ro.system.product.cpu.abilist64=",
    "ro.anr.headless=",
    "qemu.hw.mainkeys=",
)
BUILD_PROP_BLOCK = """\
# ANR product staging additions
ro.dalvik.vm.native.bridge=libndk_translation.so
ro.enable.native.bridge.exec=1
ro.dalvik.vm.isa.arm64=x86_64
ro.dalvik.vm.isa.arm=x86
ro.system.product.cpu.abilist=x86_64,arm64-v8a,x86
ro.system.product.cpu.abilist32=x86
ro.system.product.cpu.abilist64=x86_64,arm64-v8a
ro.anr.headless=1
qemu.hw.mainkeys=1
"""


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def subid_ranges(path, user):
    try:
        lines = Path(path).read_text().splitlines()
    except OSError as error:
        raise SystemExit(f"cannot read {path}: {error}")
    ranges = []
    for line in lines:
        fields = line.split(":")
        if len(fields) == 3 and fields[0] == user:
            ranges.append((int(fields[1]), int(fields[2])))
    return ranges


def reexec_in_userns():
    if os.environ.get("ANR_IMAGE_STAGER_USERNS") or os.geteuid() == 0:
        return False
    if shutil.which("unshare") is None:
        raise SystemExit("unshare is required to extract Android-owned files")
    uid = os.getuid()
    gid = os.getgid()
    user = os.environ.get("USER") or os.popen("id -un").read().strip()
    user_ranges = subid_ranges("/etc/subuid", user)
    group_ranges = subid_ranges("/etc/subgid", user)
    if not user_ranges or not group_ranges:
        raise SystemExit(
            "staging maps Android uids/gids and needs subordinate id ranges "
            "for the host user in /etc/subuid and /etc/subgid")
    command = [
        "unshare", "--user",
        f"--map-users=0:{uid}:1",
        f"--map-groups=0:{gid}:1",
    ]
    for flag, path, ranges in (
        ("--map-users", "/etc/subuid", user_ranges),
        ("--map-groups", "/etc/subgid", group_ranges),
    ):
        next_id = 1
        for start, count in ranges:
            if next_id > 65535:
                break
            # Keep the same host mapping the baseline extractor used: Android
            # uid/gid 1 maps to subordinate start + 1.
            skip = 1 if next_id == 1 else 0
            available = count - skip
            take = min(available, 65536 - next_id)
            if take <= 0:
                continue
            command.append(
                f"{flag}={next_id}:{start + skip}:{take}")
            next_id += take
        if next_id <= 65535:
            raise SystemExit(
                f"insufficient subordinate range in {path} to map Android ids")
    command.extend([
        sys.executable, os.path.abspath(__file__), *sys.argv[1:],
    ])
    env = os.environ.copy()
    env["ANR_IMAGE_STAGER_USERNS"] = "1"
    print("+ re-executing staging in user namespace", file=sys.stderr)
    os.execvpe(command[0], command, env)


def run(command):
    print("+", " ".join(str(part) for part in command), file=sys.stderr)
    result = subprocess.run([str(part) for part in command])
    if result.returncode != 0:
        raise SystemExit(f"command failed with {result.returncode}: {command[0]}")


def require_input(path, kind, label):
    if not path.exists():
        raise SystemExit(f"missing {label}: {path}")
    if kind == "file" and not path.is_file():
        raise SystemExit(f"{label} must be a regular file: {path}")
    if kind == "dir" and not path.is_dir():
        raise SystemExit(f"{label} must be a directory: {path}")
    return path


def extract_image(extractor_dir, image, dest, input_dir, name):
    link = input_dir / f"{name}.img"
    link.symlink_to(image.resolve())
    env = os.environ.copy()
    py_dir = extractor_dir / "py"
    env["PYTHONPATH"] = str(py_dir) + (
        os.pathsep + env["PYTHONPATH"] if env.get("PYTHONPATH") else "")
    run([sys.executable, py_dir / "imgextractor.py", link, dest])


def load_image_contract(path):
    path = Path(path)
    try:
        contract = json.loads(path.read_text())
    except (OSError, ValueError) as error:
        raise SystemExit(f"cannot load image contract {path}: {error}")
    if contract.get("schema") != 1:
        raise SystemExit(f"unsupported image contract schema in {path}")
    return contract


def property_values(text):
    values = {}
    for line in text.splitlines():
        if "=" in line and not line.lstrip().startswith("#"):
            key, value = line.split("=", 1)
            values[key.strip()] = value.strip()
    return values


def validate_image_contract(out_root, contract):
    """Refuse to patch when the base Android version or required anchors moved."""
    root = Path(out_root)
    root_system = root / "system/system"
    root_vendor = root / "vendor"
    errors = []
    for rel in contract.get("required_paths", []):
        path = root / rel
        if not path.exists():
            errors.append(f"expected Android anchor path missing: {rel}")
    for rel, entries in contract.get("required_zip_entries", {}).items():
        path = root / rel
        if not path.is_file():
            continue
        try:
            with zipfile.ZipFile(path) as archive:
                names = set(archive.namelist())
        except (OSError, zipfile.BadZipFile) as error:
            errors.append(f"cannot inspect anchor archive {rel}: {error}")
            continue
        for entry in entries:
            if entry not in names:
                errors.append(
                    f"expected Android anchor entry missing: {rel}!/{entry}")
    files = {
        "system": root_system / "build.prop",
        "vendor": root_vendor / "odm/etc/build.prop",
    }
    texts = {}
    lines_by_file = {}
    for name, path in files.items():
        if not path.is_file():
            errors.append(f"expected property anchor file missing: {path.relative_to(root)}")
            continue
        text = path.read_text()
        texts[name] = text
        lines_by_file[name] = set(text.splitlines())
    for section, props_key, prefixes_key in (
        ("system", "system_properties", "system_property_prefixes"),
        ("vendor", "vendor_properties", "vendor_property_prefixes"),
    ):
        text = texts.get(section)
        if text is None:
            continue
        lines = lines_by_file[section]
        values = property_values(text)
        for expected in contract.get(props_key, []):
            if expected in lines:
                continue
            key, _ = expected.split("=", 1)
            actual = values.get(key)
            if actual is None:
                errors.append(f"expected property anchor missing: {expected}")
            else:
                errors.append(
                    f"Android version/config changed: expected {expected}, got {key}={actual}")
        for key, prefix in contract.get(prefixes_key, {}).items():
            actual = values.get(key)
            if actual is None:
                errors.append(f"expected property anchor missing: {key}=...")
            elif not actual.startswith(prefix):
                errors.append(
                    f"Android version/config changed: expected {key} starting "
                    f"with {prefix!r}, got {key}={actual}")
    vendor_keys = contract.get("vendor_property_keys", [])
    if "vendor" in texts:
        values = property_values(texts["vendor"])
        for key in vendor_keys:
            if key not in values:
                errors.append(f"expected vendor property anchor missing: {key}")
    anchor = contract.get("ueventd_anchor")
    ueventd = root_system / "etc/ueventd.rc"
    if anchor and ueventd.is_file() and anchor not in ueventd.read_text():
        errors.append(f"expected ueventd anchor missing: {anchor}")
    if errors:
        raise SystemExit(
            "base image does not match the pinned Android image contract; "
            "review the base image/version and update scripts/image_contract.json "
            "and the patch code before retrying:\n  " + "\n  ".join(errors))


def rewrite_props(path, transform):
    if not path.is_file():
        raise SystemExit(f"missing property file: {path}")
    info = path.stat()
    text = path.read_text()
    new_text = transform(text)
    path.write_text(new_text)
    os.chmod(path, stat.S_IMODE(info.st_mode))
    os.chown(path, info.st_uid, info.st_gid)


def patch_system_build_prop(text):
    lines = [line for line in text.splitlines()
             if not line.startswith(BUILD_PROP_STRIP)
             and line != BUILD_PROP_MARKER]
    if not lines or lines[-1] != "# end of file":
        if lines:
            lines.append("")
    block = BUILD_PROP_BLOCK.rstrip("\n").splitlines()
    return "\n".join(lines + block) + "\n"


def patch_odm_build_prop(text):
    replacements = {
        "ro.odm.product.cpu.abilist": "ro.odm.product.cpu.abilist=x86_64,arm64-v8a,x86",
        "ro.odm.product.cpu.abilist32": "ro.odm.product.cpu.abilist32=x86",
        "ro.odm.product.cpu.abilist64": "ro.odm.product.cpu.abilist64=x86_64,arm64-v8a",
    }
    seen = set()
    lines = []
    for line in text.splitlines():
        key = line.split("=", 1)[0]
        if key in replacements:
            lines.append(replacements[key])
            seen.add(key)
        else:
            lines.append(line)
    missing = sorted(set(replacements).difference(seen))
    if missing:
        raise SystemExit(
            f"vendor/odm/etc/build.prop lacks ABI properties: {missing}")
    return "\n".join(lines) + "\n"


def patch_ueventd(text):
    if "uevent_socket_rcvbuf_size 16M" not in text:
        raise SystemExit(
            "ueventd.rc lacks expected uevent_socket_rcvbuf_size 16M line")
    return text.replace(
        "uevent_socket_rcvbuf_size 16M",
        "uevent_socket_rcvbuf_size 1M")


def copy_entry(src, dst, uid=None, gid=None, mode=None):
    info = src.lstat()
    if stat.S_ISLNK(info.st_mode):
        if dst.exists() or dst.is_symlink():
            raise SystemExit(f"overlay would overwrite existing path: {dst}")
        os.symlink(os.readlink(src), dst)
        os.lchown(dst, info.st_uid if uid is None else uid,
                  info.st_gid if gid is None else gid)
        return
    if not stat.S_ISREG(info.st_mode):
        raise SystemExit(f"unsupported overlay entry: {src}")
    if dst.exists() or dst.is_symlink():
        raise SystemExit(f"overlay would overwrite existing path: {dst}")
    shutil.copyfile(src, dst)
    os.chown(dst, info.st_uid if uid is None else uid,
             info.st_gid if gid is None else gid)
    os.chmod(dst, stat.S_IMODE(info.st_mode) if mode is None else mode)


def merge_overlay(overlay_root, system_root):
    records = []

    def walk(src_dir, dst_dir, prefix):
        entries = sorted(os.scandir(src_dir), key=lambda entry: entry.name)
        for entry in entries:
            rel = f"{prefix}/{entry.name}" if prefix else entry.name
            src = Path(entry.path)
            dst = dst_dir / entry.name
            info = entry.stat(follow_symlinks=False)
            if stat.S_ISDIR(info.st_mode):
                if dst.exists():
                    if not dst.is_dir() or dst.is_symlink():
                        raise SystemExit(
                            f"overlay directory conflicts with file: {dst}")
                else:
                    os.mkdir(dst)
                    os.chown(dst, info.st_uid, info.st_gid)
                    os.chmod(dst, stat.S_IMODE(info.st_mode))
                walk(src, dst, rel)
            else:
                uid, gid, mode = info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)
                if rel.startswith("bin/arm64/") or rel == (
                        "bin/ndk_translation_program_runner_binfmt_misc_arm64"):
                    gid = 2000
                copy_entry(src, dst, uid=uid, gid=gid, mode=mode)
                record = {
                    "path": rel,
                    "mode": f"{mode:04o}",
                    "uid": uid,
                    "gid": gid,
                }
                if stat.S_ISLNK(info.st_mode):
                    record["link"] = os.readlink(src)
                else:
                    record["size"] = info.st_size
                    record["sha256"] = sha256_file(src)
                records.append(record)

    walk(overlay_root, system_root, "")
    records.sort(key=lambda item: item["path"])
    return records


def install_asset(src, dst, mode, uid=0, gid=0):
    if dst.exists() or dst.is_symlink():
        raise SystemExit(f"refusing to overwrite staged file: {dst}")
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    os.chown(dst, uid, gid)
    os.chmod(dst, mode)


def apply_trim(root_system):
    removed = []
    missing = []
    for rel in TRIM_COMPONENTS:
        path = root_system / rel
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
            removed.append(rel)
        else:
            missing.append(rel)
    for rel in TRIM_BOOT_ANIMATION:
        path = root_system / rel
        if path.is_symlink() or path.is_file():
            path.unlink()
            removed.append(rel)
        else:
            missing.append(rel)
    if missing:
        raise SystemExit("trim profile expected paths are missing: " +
                         ", ".join(missing))
    return sorted(removed)


def proprietary_components(root_system):
    found = []
    for app_dir in APP_DIRS:
        directory = root_system / app_dir
        if not directory.is_dir():
            continue
        for entry in sorted(os.listdir(directory)):
            for marker in GMS_MARKERS:
                if marker.lower() in entry.lower():
                    found.append(f"{app_dir}/{entry}")
                    break
    return found


def validate_staged(out_root, allow_external_gms=False):
    system_root = out_root / "system"
    root_system = system_root / "system"
    root_vendor = out_root / "vendor"
    errors = []
    build_prop = root_system / "build.prop"
    if not build_prop.is_file():
        errors.append("missing system/build.prop")
    elif "ro.anr.headless=1" not in build_prop.read_text().splitlines():
        errors.append("system/build.prop lacks exact ro.anr.headless=1")
    required = (
        (root_system / "bin/init", "executable", "system/bin/init"),
        (root_system / "bin/anr-root", "file", "system/bin/anr-root"),
        (root_system / "bin/anr-su", "file", "system/bin/anr-su"),
        (root_system / "bin/anr-allocator", "file", "system/bin/anr-allocator"),
        (root_system / "bin/anr-modules", "file", "system/bin/anr-modules"),
        (root_system / "etc/init/anr-root.rc", "file", "system/etc/init/anr-root.rc"),
        (root_system / "etc/init/anr-modules.rc", "file",
         "system/etc/init/anr-modules.rc"),
        (root_system / "etc/init/anr-allocator.rc", "file",
         "system/etc/init/anr-allocator.rc"),
        (root_system / "etc/ueventd.rc", "file", "system/etc/ueventd.rc"),
        (root_system / "lib64/libndk_translation.so", "file",
         "system/lib64/libndk_translation.so"),
        (root_vendor / "odm/etc", "dir", "vendor/odm/etc"),
        (root_vendor / "waydroid.prop", "file", "vendor/waydroid.prop"),
        (root_vendor / "etc/vintf/manifest/anr-allocator.xml", "file",
         "vendor/etc/vintf/manifest/anr-allocator.xml"),
    )
    for path, kind, label in required:
        if kind == "dir":
            ok = path.is_dir()
        elif kind == "executable":
            ok = path.is_file() and os.access(path, os.X_OK)
        else:
            ok = path.is_file()
        if not ok:
            errors.append(f"missing {kind}: {label}")
    if root_system.is_dir():
        if "uevent_socket_rcvbuf_size 1M" not in (
                root_system / "etc/ueventd.rc").read_text():
            errors.append("ueventd.rc still has non-portable socket rcvbuf")
        if "ro.odm.product.cpu.abilist=x86_64,arm64-v8a,x86" not in (
                root_vendor / "odm/etc/build.prop").read_text():
            errors.append("vendor odm build.prop lacks arm64-v8a abilist")
        if "ro.hardware.gralloc=minigbm_gbm_mesa" not in (
                root_vendor / "waydroid.prop").read_text():
            errors.append("vendor/waydroid.prop lacks host graphics overrides")
        gms_components = proprietary_components(root_system)
        if gms_components and not allow_external_gms:
            for component in gms_components:
                errors.append(f"proprietary GMS component found: {component}")
    config_root = out_root / "config"
    for part, marker in (
        ("system", "/system/ u:object_r:rootfs:s0"),
        ("vendor", "/vendor(/.*)? u:object_r:vendor_file:s0"),
    ):
        ctx = config_root / part / f"{part}_file_contexts"
        if not ctx.is_file():
            errors.append(f"missing base file_contexts: {part}")
        elif marker not in ctx.read_text().splitlines():
            errors.append(f"{part} file_contexts lacks base root rule")
    if errors:
        raise SystemExit("staged tree validation failed:\n  " +
                         "\n  ".join(errors))


def normalize_timestamps(root):
    for dirpath, dirnames, filenames in os.walk(root):
        for name in filenames:
            path = Path(dirpath) / name
            try:
                os.utime(path, (FIXED_MTIME, FIXED_MTIME),
                         follow_symlinks=False)
            except (NotImplementedError, PermissionError):
                pass
        for name in dirnames:
            path = Path(dirpath) / name
            try:
                os.utime(path, (FIXED_MTIME, FIXED_MTIME),
                         follow_symlinks=False)
            except (NotImplementedError, PermissionError):
                pass
    os.utime(root, (FIXED_MTIME, FIXED_MTIME))


def stage(args):
    out = Path(args.out).resolve()
    if out.exists() or out.is_symlink():
        raise SystemExit(f"output path already exists: {out}")
    base_system = require_input(
        Path(args.base_system).resolve(), "file", "base system image")
    base_vendor = require_input(
        Path(args.base_vendor).resolve(), "file", "base vendor image")
    contract_path = require_input(
        Path(args.image_contract).resolve(), "file", "image contract")
    contract = load_image_contract(contract_path)
    tools_dir = require_input(
        Path(args.tools).resolve(), "dir", "RomTools tool directory")
    extractor_dir = tools_dir
    require_input(extractor_dir / "py/imgextractor.py", "file",
                  "imgextractor.py")
    require_input(extractor_dir / "py/ext4.py", "file", "ext4.py")
    overlay_root = require_input(
        Path(args.native_bridge_overlay).resolve(), "dir",
        "native bridge overlay")
    for rel in OVERLAY_REQUIRED:
        require_input(overlay_root / rel, "file", f"native bridge overlay {rel}")
    binaries = {
        "anr_root": require_input(
            Path(args.anr_root).resolve(), "file", "anr-root binary"),
        "anr_su": require_input(
            Path(args.anr_su).resolve(), "file", "anr-su binary"),
        "anr_allocator": require_input(
            Path(args.anr_allocator).resolve(), "file", "anr-allocator binary"),
        "anr_modules": require_input(
            Path(args.anr_modules).resolve(), "file", "anr-modules binary"),
    }
    rc_root = require_input(
        REPO_ROOT / "crates/anr-su/anr-root.rc", "file", "root init rc")
    rc_modules = require_input(
        REPO_ROOT / "crates/anr-su/anr-modules.rc", "file", "module runtime init rc")
    rc_allocator = require_input(
        REPO_ROOT / "crates/graphics-bridge/allocator/anr-allocator.rc",
        "file", "allocator init rc")
    xml_allocator = require_input(
        REPO_ROOT / "crates/graphics-bridge/allocator/anr-allocator.xml",
        "file", "allocator VINTF manifest")
    if not args.native_bridge_provenance.strip():
        raise SystemExit("--native-bridge-provenance must not be empty")

    out.parent.mkdir(parents=True, exist_ok=True)
    if out.parent == out:
        raise SystemExit("invalid output directory")
    work = Path(tempfile.mkdtemp(prefix=f".{out.name}.tmp.", dir=out.parent))
    try:
        input_dir = work / "inputs"
        input_dir.mkdir()
        tree = work
        extract_image(extractor_dir, base_system, tree, input_dir, "system")
        extract_image(extractor_dir, base_vendor, tree, input_dir, "vendor")
        for link in input_dir.iterdir():
            link.unlink()
        input_dir.rmdir()
        # Extraction creates <tree>/system and <tree>/vendor directly; the
        # temporary tree root itself becomes the staged tree.
        root_system = tree / "system/system"
        root_vendor = tree / "vendor"
        if not (root_system / "build.prop").is_file():
            raise SystemExit("base system extraction did not yield build.prop")
        if not (root_vendor / "odm/etc/build.prop").is_file():
            raise SystemExit("base vendor extraction did not yield odm props")
        # Validate the Android version and every anchor before modifying a
        # property or file in the temporary tree.
        validate_image_contract(tree, contract)
        gms_components = proprietary_components(root_system)
        if gms_components and not args.allow_external_gms:
            raise SystemExit(
                f"base image contains proprietary GMS component: {gms_components[0]}")

        rewrite_props(root_system / "etc/ueventd.rc", patch_ueventd)
        rewrite_props(root_system / "build.prop", patch_system_build_prop)
        rewrite_props(root_vendor / "odm/etc/build.prop", patch_odm_build_prop)
        rewrite_props(root_vendor / "waydroid.prop", lambda _: WAYDROID_PROPS)

        trimmed = apply_trim(root_system) if args.trim else []
        overlay_records = merge_overlay(overlay_root, root_system)

        install_asset(binaries["anr_root"],
                      root_system / "bin/anr-root", 0o755, 0, 2000)
        install_asset(binaries["anr_su"],
                      root_system / "bin/anr-su", 0o755, 0, 2000)
        install_asset(binaries["anr_allocator"],
                      root_system / "bin/anr-allocator", 0o755, 0, 2000)
        install_asset(binaries["anr_modules"],
                      root_system / "bin/anr-modules", 0o755, 0, 2000)
        install_asset(rc_root, root_system / "etc/init/anr-root.rc", 0o644)
        install_asset(rc_modules, root_system / "etc/init/anr-modules.rc", 0o644)
        install_asset(rc_allocator,
                      root_system / "etc/init/anr-allocator.rc", 0o644)
        install_asset(xml_allocator,
                      root_vendor / "etc/vintf/manifest/anr-allocator.xml",
                      0o644)

        validate_staged(tree, allow_external_gms=args.allow_external_gms)
        normalize_timestamps(tree / "system")
        normalize_timestamps(tree / "vendor")

        staging = {
            "schema": 1,
            "arch": "x86_64",
            "fixed_mtime": FIXED_MTIME,
            "image_contract": {
                "path": str(contract_path),
                "sha256": sha256_file(contract_path),
                "android_release": contract.get("android_release"),
                "android_sdk": contract.get("android_sdk"),
                "build_id": contract.get("build_id"),
            },
            "base": {
                "system": {
                    "path": str(base_system),
                    "sha256": sha256_file(base_system),
                },
                "vendor": {
                    "path": str(base_vendor),
                    "sha256": sha256_file(base_vendor),
                },
            },
            "native_bridge": {
                "path": str(overlay_root),
                "provenance": args.native_bridge_provenance.strip(),
                "redistribution_reviewed": False,
                "files": overlay_records,
            },
            "artifacts": {
                name: {
                    "path": str(path),
                    "sha256": sha256_file(path),
                }
                for name, path in sorted(binaries.items())
            },
            "repo_assets": {
                str(rel): sha256_file(REPO_ROOT / rel)
                for rel in (
                    "crates/anr-su/anr-root.rc",
                    "crates/anr-su/anr-modules.rc",
                    "crates/graphics-bridge/allocator/anr-allocator.rc",
                    "crates/graphics-bridge/allocator/anr-allocator.xml",
                )
            },
            "trim": {
                "profile": "minimal" if args.trim else "none",
                "removed": trimmed,
            },
            "external_gms": {
                "allowed_for_local_testing": bool(args.allow_external_gms),
                "components": proprietary_components(
                    tree / "system" / "system"),
            },
            "transformations": [
                "system/system/etc/ueventd.rc: uevent_socket_rcvbuf_size 16M -> 1M",
                "system/system/build.prop: target ABI, native bridge and ro.anr.headless=1 properties",
                "vendor/odm/etc/build.prop: ABI lists include arm64-v8a",
                "vendor/waydroid.prop: host graphics and session overrides",
                "native bridge overlay merged from caller-supplied directory",
                "embedded root/allocator/module-runtime binaries and init/VINTF assets installed",
                ("F-60 minimal trim: removed %d stock/wallpaper/telephony/boot-animation paths"
                 % len(trimmed)) if args.trim else
                "extra trimming: none (ADR-0008 requires module audit and live validation)",
            ],
            "notice": (
                "Base images are caller-supplied open-source AOSP/LineageOS "
                "inputs. The native bridge overlay is caller-supplied and is "
                "not redistributed by this repository; verify its provenance "
                "and usage rights before distribution."),
        }
        (tree / "staging.json").write_text(
            json.dumps(staging, indent=2, sort_keys=True) + "\n")
        os.rename(work, out)
    except BaseException:
        shutil.rmtree(work, ignore_errors=True)
        raise
    print(f"staged clean-room tree in {out}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-system", required=True,
                        help="open-source VANILLA system raw ext4 image")
    parser.add_argument("--base-vendor", required=True,
                        help="matching MAINLINE vendor raw ext4 image")
    parser.add_argument("--out", required=True,
                        help="new output tree directory (must not exist)")
    parser.add_argument("--tools", default=os.environ.get("ROMTOOLS_BIN"),
                        help="RomTools bin directory with py/imgextractor.py")
    parser.add_argument("--native-bridge-overlay", required=True,
                        help="caller-supplied authorized translator overlay "
                             "root (system/lib64, system/bin, system/etc layout)")
    parser.add_argument("--native-bridge-provenance", required=True,
                        help="recorded source/license note for the overlay")
    parser.add_argument("--image-contract",
                        default=str(DEFAULT_IMAGE_CONTRACT),
                        help="pinned Android version and anchor contract "
                             "(default: scripts/image_contract.json)")
    parser.add_argument("--anr-root", required=True,
                        help="x86_64-linux-android rootsvc binary")
    parser.add_argument("--anr-su", required=True,
                        help="x86_64-linux-android anr-su binary")
    parser.add_argument("--anr-allocator", required=True,
                        help="x86_64-linux-android anr-allocator binary")
    parser.add_argument("--anr-modules", required=True,
                        help="x86_64-linux-android anr-modules binary")
    parser.add_argument("--allow-external-gms", action="store_true",
                        help="local testing only: keep externally provisioned GMS "
                             "packages in the staged tree (never committed or redistributed)")
    parser.add_argument("--trim", action="store_true",
                        help="apply the conservative F-60 minimal trim profile; "
                             "requires live validation of the resulting image")
    args = parser.parse_args()
    if args.tools is None:
        raise SystemExit("--tools or ROMTOOLS_BIN is required")
    reexec_in_userns()
    stage(args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
