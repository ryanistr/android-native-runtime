#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${DIST_DIR:-/home/antigravity/dist}"
VERSION="0.1.0"
ARCH="amd64"

echo "[build-dist] Repo: ${REPO_DIR}"
echo "[build-dist] Output: ${DIST_DIR}"

mkdir -p "${DIST_DIR}"

echo "[build-dist] Building release binaries (anr, anr-launcher, anr-su)..."
cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml" \
  -p anr-cli -p launcher -p anr-su

BIN_DIR="${REPO_DIR}/target/release"
for bin in anr anr-launcher anr-su; do
  if [[ ! -x "${BIN_DIR}/${bin}" ]]; then
    echo "ERROR: expected release binary ${BIN_DIR}/${bin} not found" >&2
    exit 1
  fi
done

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

# 1. Build .deb package
DEB_ROOT="${STAGE_DIR}/deb"
mkdir -p "${DEB_ROOT}/DEBIAN" \
  "${DEB_ROOT}/usr/bin" \
  "${DEB_ROOT}/usr/share/applications" \
  "${DEB_ROOT}/usr/share/icons/hicolor/scalable/apps"

cp "${SCRIPT_DIR}/deb/DEBIAN/control" "${DEB_ROOT}/DEBIAN/control"
install -m 0755 "${BIN_DIR}/anr" "${DEB_ROOT}/usr/bin/anr"
install -m 0755 "${BIN_DIR}/anr-launcher" "${DEB_ROOT}/usr/bin/anr-launcher"
install -m 0755 "${BIN_DIR}/anr-su" "${DEB_ROOT}/usr/bin/anr-su"
install -m 0644 "${SCRIPT_DIR}/anr-launcher.desktop" "${DEB_ROOT}/usr/share/applications/anr-launcher.desktop"
install -m 0644 "${SCRIPT_DIR}/anr-launcher.svg" "${DEB_ROOT}/usr/share/icons/hicolor/scalable/apps/anr-launcher.svg"

DEB_OUT="${DIST_DIR}/android-native-runtime_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "${DEB_ROOT}" "${DEB_OUT}"
echo "[build-dist] Built ${DEB_OUT}"

# 2. Build binary .tar.gz
BIN_PKG_NAME="android-native-runtime-${VERSION}-linux-x86_64"
BIN_STAGE="${STAGE_DIR}/${BIN_PKG_NAME}"
mkdir -p "${BIN_STAGE}"
install -m 0755 "${BIN_DIR}/anr" "${BIN_STAGE}/anr"
install -m 0755 "${BIN_DIR}/anr-launcher" "${BIN_STAGE}/anr-launcher"
install -m 0755 "${BIN_DIR}/anr-su" "${BIN_STAGE}/anr-su"
install -m 0644 "${SCRIPT_DIR}/anr-launcher.desktop" "${BIN_STAGE}/anr-launcher.desktop"
install -m 0644 "${SCRIPT_DIR}/anr-launcher.svg" "${BIN_STAGE}/anr-launcher.svg"
install -m 0644 "${REPO_DIR}/README.md" "${BIN_STAGE}/README.md"

BIN_TAR_OUT="${DIST_DIR}/${BIN_PKG_NAME}.tar.gz"
tar -C "${STAGE_DIR}" -czf "${BIN_TAR_OUT}" "${BIN_PKG_NAME}"
echo "[build-dist] Built ${BIN_TAR_OUT}"

# 3. Build source .tar.gz (excluding target/, .git/, and any proprietary binaries/APKs)
SRC_PKG_NAME="android-native-runtime-${VERSION}-src"
SRC_TAR_OUT="${DIST_DIR}/${SRC_PKG_NAME}.tar.gz"
tar -C "$(dirname "${REPO_DIR}")" \
  --exclude='target' \
  --exclude='.git' \
  --exclude='*.apk' \
  --exclude='*.apks' \
  --exclude='*.xapk' \
  --exclude='*.so' \
  --transform="s|^$(basename "${REPO_DIR}")|${SRC_PKG_NAME}|" \
  -czf "${SRC_TAR_OUT}" "$(basename "${REPO_DIR}")"
echo "[build-dist] Built ${SRC_TAR_OUT}"

echo "[build-dist] Done."
