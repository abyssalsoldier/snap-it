#!/usr/bin/env bash
# Builds Snap It's macOS app bundle (dist/Snap It.app) and DMG installer.
#
# Usage:
#   ./scripts/package-mac.sh                 # build, generate icns, bundle, ad-hoc sign, DMG
#   ./scripts/package-mac.sh --icon-only     # generate assets/snapit.icns only
#   ./scripts/package-mac.sh --dry-run       # validate inputs and print planned steps
#   ./scripts/package-mac.sh --skip-build    # repackage an existing release binary
#   CODESIGN_IDENTITY="Developer ID Application: ..." ./scripts/package-mac.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${ROOT}"

OUT_DIR="${ROOT}/dist"
ARCH="$(uname -m)"
DRY_RUN=0
ICON_ONLY=0
SKIP_BUILD=0

usage() {
  cat <<'EOF'
Usage: scripts/package-mac.sh [OPTIONS]

Options:
  --dry-run        Validate inputs and print planned steps without building/signing/DMG
  --icon-only      Generate assets/snapit.icns via make_icon + iconutil and exit
  --skip-build     Skip cargo build --release and reuse target/release/snapit
  --out-dir DIR    Output directory (default: dist)
  --arch ARCH      Architecture label for DMG filename (default: uname -m)
  -h, --help       Show this help message

Environment:
  CODESIGN_IDENTITY  Optional codesign identity. When unset, ad-hoc signing (-) is used.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --icon-only)
      ICON_ONLY=1
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --out-dir)
      if [[ $# -lt 2 ]]; then
        echo "error: --out-dir requires a path" >&2
        exit 2
      fi
      OUT_DIR="$2"
      shift 2
      ;;
    --arch)
      if [[ $# -lt 2 ]]; then
        echo "error: --arch requires a value" >&2
        exit 2
      fi
      ARCH="$2"
      shift 2
      ;;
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
done

# Read workspace version from Cargo.toml (single source of truth).
VERSION="$(awk -F'"' '/^version[[:space:]]*=[[:space:]]*"/ { print $2; exit }' Cargo.toml)"
if [[ -z "${VERSION}" ]]; then
  echo "error: version not found in Cargo.toml" >&2
  exit 1
fi
if [[ ! "${VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "error: expected x.y.z version in Cargo.toml, got '${VERSION}'" >&2
  exit 1
fi

CARGO_BIN="$(command -v cargo || true)"
if [[ -z "${CARGO_BIN}" && -x "${HOME}/.cargo/bin/cargo" ]]; then
  CARGO_BIN="${HOME}/.cargo/bin/cargo"
fi

PLIST_TEMPLATE="${ROOT}/macos/Info.plist"
if [[ ! -f "${PLIST_TEMPLATE}" ]]; then
  echo "error: missing ${PLIST_TEMPLATE}" >&2
  exit 1
fi

APP_NAME="Snap It"
APP_BUNDLE="${OUT_DIR}/${APP_NAME}.app"
DMG_PATH="${OUT_DIR}/SnapIt-${VERSION}-macos-${ARCH}.dmg"
ICNS_ASSETS="${ROOT}/assets/snapit.icns"

echo "Snap It ${VERSION} (macos-${ARCH})"

if [[ "${DRY_RUN}" -eq 1 ]]; then
  echo "[dry-run] cargo: ${CARGO_BIN:-<not found>}"
  echo "[dry-run] iconutil: $(command -v iconutil || echo '<not found>')"
  echo "[dry-run] codesign: $(command -v codesign || echo '<not found>')"
  echo "[dry-run] hdiutil: $(command -v hdiutil || echo '<not found>')"
  if [[ "${ICON_ONLY}" -eq 1 ]]; then
    echo "[dry-run] would generate ${ICNS_ASSETS} via make_icon + iconutil"
  else
    echo "[dry-run] would build: cargo build --release -p snap-it --bin snapit"
    echo "[dry-run] would generate snapit.icns via make_icon + iconutil"
    echo "[dry-run] would assemble: ${APP_BUNDLE}"
    if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
      echo "[dry-run] would codesign with CODESIGN_IDENTITY (hardened runtime + timestamp)"
    else
      echo "[dry-run] would ad-hoc codesign (--sign -)"
    fi
    echo "[dry-run] would package: ${DMG_PATH}"
  fi
  exit 0
fi

if [[ -z "${CARGO_BIN}" ]]; then
  echo "error: cargo not found (checked PATH and ~/.cargo/bin/cargo)" >&2
  exit 1
fi
if ! command -v iconutil >/dev/null 2>&1; then
  echo "error: iconutil not found (macOS required)" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/snapit-mac.XXXXXX")"
cleanup() {
  rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

generate_icns() {
  local icns_out="$1"
  local iconset_dir="${WORK_DIR}/snapit.iconset"
  echo "==> Generating macOS iconset and .icns"
  "${CARGO_BIN}" run -p snapit-gfx --example make_icon -- --no-ico --iconset "${iconset_dir}"
  mkdir -p "$(dirname "${icns_out}")"
  iconutil -c icns -o "${icns_out}" "${iconset_dir}"
  echo "    wrote ${icns_out}"
}

if [[ "${ICON_ONLY}" -eq 1 ]]; then
  generate_icns "${ICNS_ASSETS}"
  exit 0
fi

for tool in codesign hdiutil plutil shasum; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "error: ${tool} not found (macOS required)" >&2
    exit 1
  fi
done

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "==> Building release binary (snap-it / snapit)"
  "${CARGO_BIN}" build --release -p snap-it --bin snapit
fi

BIN_PATH="${ROOT}/target/release/snapit"
if [[ ! -x "${BIN_PATH}" ]]; then
  echo "error: ${BIN_PATH} not found or not executable (run without --skip-build)" >&2
  exit 1
fi

ICNS_TMP="${WORK_DIR}/snapit.icns"
generate_icns "${ICNS_TMP}"

echo "==> Assembling ${APP_BUNDLE}"
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"
cp "${BIN_PATH}" "${APP_BUNDLE}/Contents/MacOS/snapit"
chmod 755 "${APP_BUNDLE}/Contents/MacOS/snapit"
cp "${ICNS_TMP}" "${APP_BUNDLE}/Contents/Resources/snapit.icns"
sed "s/@VERSION@/${VERSION}/g" "${PLIST_TEMPLATE}" > "${APP_BUNDLE}/Contents/Info.plist"
plutil -lint "${APP_BUNDLE}/Contents/Info.plist"

echo "==> Codesigning ${APP_BUNDLE}"
if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
  codesign --force --deep --options runtime --timestamp --sign "${CODESIGN_IDENTITY}" "${APP_BUNDLE}"
else
  codesign --force --deep --sign - "${APP_BUNDLE}"
fi
codesign --verify --deep --strict "${APP_BUNDLE}"

echo "==> Packaging ${DMG_PATH}"
DMG_STAGE="${WORK_DIR}/dmg-stage"
mkdir -p "${DMG_STAGE}"
cp -R "${APP_BUNDLE}" "${DMG_STAGE}/"
ln -s /Applications "${DMG_STAGE}/Applications"
mkdir -p "${OUT_DIR}"
rm -f "${DMG_PATH}"
hdiutil create \
  -volname "${APP_NAME} ${VERSION}" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}"

CHECKSUM_FILE="${OUT_DIR}/SHA256SUMS-macos-${ARCH}.txt"
(cd "${OUT_DIR}" && shasum -a 256 "$(basename "${DMG_PATH}")" > "$(basename "${CHECKSUM_FILE}")")

echo "Done:"
echo "  ${APP_BUNDLE}"
echo "  ${DMG_PATH}"
echo "  ${CHECKSUM_FILE}"
