#!/usr/bin/env bash
# Read-only preflight audit and dry-run boot plan helper for local GApps testing.
# Never invokes sudo, never mounts filesystems, never writes state, and stores no credentials.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

IMAGE_DIR="${ANR_GAPPS_IMAGE_DIR:-/home/ryanistr/Projects/Misc/Android-Linux/images/gapps}"
SYSTEM_IMG="$IMAGE_DIR/system.img"
VENDOR_IMG="$IMAGE_DIR/vendor.img"
MANIFEST_JSON="$IMAGE_DIR/manifest.json"

BINDER_NODES=(
  "/dev/binderfs/binder"
  "/dev/binderfs/hwbinder"
  "/dev/binderfs/vndbinder"
)
RENDER_NODE="/dev/dri/renderD128"

usage() {
  cat <<'EOF'
Usage: prepare_gapps_boot.sh [--print-plan | --audit | --help]

Read-only helper for auditing local GApps image paths, hardened container
requirements, and the ANR dry-run boot plan.

Options:
  --audit       Run read-only preflight checks (default when no option is given).
  --print-plan  Call `anr --json runtime plan` (JSON on stdout; read-only
                audit notes and caveats on stderr).
  -h, --help    Show this help message and exit.

Environment overrides:
  ANR_BIN              Path to the `anr` CLI binary.
  ANR_GAPPS_IMAGE_DIR  Directory containing system.img, vendor.img,
                       and manifest.json (default: /home/ryanistr/Projects/Misc/Android-Linux/images/gapps).

Safety:
  - Read-only only: never runs sudo, never mounts filesystems, never mutates state.
  - Zero credentials are stored or accepted by this script.
EOF
}

resolve_anr_bin() {
  if [[ -n "${ANR_BIN:-}" ]]; then
    if [[ -x "$ANR_BIN" ]]; then
      printf '%s\n' "$ANR_BIN"
      return 0
    fi
    echo "error: ANR_BIN='$ANR_BIN' is not executable" >&2
    return 1
  fi
  if command -v anr >/dev/null 2>&1; then
    command -v anr
    return 0
  fi
  if [[ -x "$REPO_ROOT/target/release/anr" ]]; then
    printf '%s\n' "$REPO_ROOT/target/release/anr"
    return 0
  fi
  if [[ -x "$REPO_ROOT/target/debug/anr" ]]; then
    printf '%s\n' "$REPO_ROOT/target/debug/anr"
    return 0
  fi
  echo "error: could not locate 'anr' binary (set ANR_BIN or run cargo build -p anr-cli)" >&2
  return 1
}

check_path() {
  local label="$1"
  local path="$2"
  local stream="${3:-1}"
  if [[ -e "$path" ]]; then
    printf '  [PRESENT] %s: %s\n' "$label" "$path" >&"$stream"
  else
    printf '  [MISSING] %s: %s\n' "$label" "$path" >&"$stream"
  fi
}

print_audit_report() {
  local stream="${1:-1}"
  cat >&"$stream" <<EOF
ANR local GApps preflight audit (read-only; no sudo, no mounts)
==============================================================
Image paths (expected on $IMAGE_DIR):
EOF
  check_path "system" "$SYSTEM_IMG" "$stream"
  check_path "vendor" "$VENDOR_IMG" "$stream"
  check_path "manifest" "$MANIFEST_JSON" "$stream"

  cat >&"$stream" <<EOF

Hardened isolation requirements:
  - Namespaces: CLONE_NEWNET mandatory (alongside CLONE_NEWNS, CLONE_NEWPID,
    CLONE_NEWIPC, CLONE_NEWUTS) so host networking is never touched.
  - sysfs mount: ro,nosuid,noexec,nodev so Android ueventd never triggers host
    kernel uevents.

Device nodes:
EOF
  local node
  for node in "${BINDER_NODES[@]}"; do
    check_path "binderfs" "$node" "$stream"
  done
  check_path "render-node (AMD Radeon / minigbm_gbm_mesa, mesa, radeon)" "$RENDER_NODE" "$stream"

  cat >&"$stream" <<'EOF'

Honest caveats:
  - ARM64 native bridge is still required for Honkai: Star Rail (stock
    LineageOS 20.0 x86_64 sets ro.dalvik.vm.native.bridge=0).
  - Live Wayland presenter is still in progress.
  - Play Store login must be performed interactively by the user inside the
    Android app UI. Zero credentials are stored in scripts or documentation.
EOF
}

mode="audit"
if [[ $# -gt 1 ]]; then
  echo "error: expected at most one argument" >&2
  usage >&2
  exit 2
fi
if [[ $# -eq 1 ]]; then
  case "$1" in
    --print-plan) mode="print-plan" ;;
    --audit) mode="audit" ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
fi

anr_bin="$(resolve_anr_bin)"

if [[ "$mode" == "print-plan" ]]; then
  "$anr_bin" --json runtime plan
  echo "" >&2
  print_audit_report 2
else
  print_audit_report 1
  echo ""
  echo "Dry-run boot plan summary ($anr_bin --json runtime plan):"
  "$anr_bin" --json runtime plan | python3 -c '
import json, sys
data = json.load(sys.stdin)
ns = data.get("namespace_flags", {})
print("  dry_run:", data.get("dry_run"), "dry_run_validated:", data.get("dry_run_validated"))
print("  clone_newnet:", ns.get("clone_newnet"), "flags=", ns.get("flags"))
for m in data.get("mounts", []):
    src = m.get("source", "")
    if m.get("kind") == "sysfs" or "binder" in src or "renderD128" in src:
        print("  mount:", m.get("kind"), src, "->", m.get("target"), "opts=", m.get("options"))
blockers = data.get("blockers", [])
if blockers:
    print("  blockers:", blockers)
'
fi
