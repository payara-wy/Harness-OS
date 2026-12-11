#!/usr/bin/env bash
# Install official Apple SF Pro fonts locally into ~/.local/share/fonts/SFPro
# For personal, non-commercial use only (downloads directly from Apple Developer Resources).
# Security (fail-closed by default):
#   SF_PRO_DMG_SHA256="<expected-sha256>" ./scripts/install-sf-pro.sh
#   # Or explicitly opt out of checksum verification:
#   ./scripts/install-sf-pro.sh --allow-unverified
set -euo pipefail

ALLOW_UNVERIFIED=0
for arg in "$@"; do
  case "${arg}" in
    --allow-unverified)
      ALLOW_UNVERIFIED=1
      ;;
    -h|--help)
      echo "Usage: SF_PRO_DMG_SHA256=<sha256> $0"
      echo "   or: $0 --allow-unverified"
      exit 0
      ;;
    *)
      echo "ERROR: Unknown argument '${arg}'. Use --allow-unverified or set SF_PRO_DMG_SHA256." >&2
      exit 2
      ;;
  esac
done

DEST="${HOME}/.local/share/fonts/SFPro"
DMG_URL="https://devimages-cdn.apple.com/design/resources/download/SF-Pro.dmg"
EXPECTED_SHA256="${SF_PRO_DMG_SHA256:-}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

if ! command -v 7z >/dev/null 2>&1; then
  echo "ERROR: '7z' (p7zip-full) is required to extract SF-Pro.dmg. Install via: sudo apt-get install -y p7zip-full" >&2
  exit 1
fi

echo "==> Downloading official Apple SF-Pro.dmg..."
curl -fL --proto '=https' --tlsv1.2 "${DMG_URL}" -o "${TMP_DIR}/SF-Pro.dmg"

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA256="$(sha256sum "${TMP_DIR}/SF-Pro.dmg" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA256="$(shasum -a 256 "${TMP_DIR}/SF-Pro.dmg" | awk '{print $1}')"
else
  ACTUAL_SHA256=""
fi

if [ -n "${ACTUAL_SHA256}" ]; then
  echo "==> Downloaded SF-Pro.dmg SHA-256: ${ACTUAL_SHA256}"
fi

if [ -n "${EXPECTED_SHA256}" ]; then
  if [ -z "${ACTUAL_SHA256}" ]; then
    echo "ERROR: SF_PRO_DMG_SHA256 was set, but neither sha256sum nor shasum is installed." >&2
    exit 1
  fi
  if [ "${ACTUAL_SHA256,,}" != "${EXPECTED_SHA256,,}" ]; then
    echo "ERROR: SF-Pro.dmg SHA-256 mismatch!" >&2
    echo "  expected: ${EXPECTED_SHA256}" >&2
    echo "  actual:   ${ACTUAL_SHA256}" >&2
    exit 1
  fi
  echo "==> SHA-256 verification passed."
elif [ "${ALLOW_UNVERIFIED}" -eq 1 ]; then
  echo "WARNING: --allow-unverified specified; proceeding without SHA-256 pinning." >&2
else
  echo "ERROR: Refusing to extract unverified remote DMG (fail-closed)." >&2
  if [ -n "${ACTUAL_SHA256}" ]; then
    echo "  Verify the downloaded hash above, then re-run with:" >&2
    echo "    SF_PRO_DMG_SHA256=${ACTUAL_SHA256} $0" >&2
  fi
  echo "  Or bypass explicitly with:" >&2
  echo "    $0 --allow-unverified" >&2
  exit 1
fi

echo "==> Extracting SF Pro Text, Display & Rounded weights..."
7z x -y "${TMP_DIR}/SF-Pro.dmg" -o"${TMP_DIR}/dmg" >/dev/null
PKG="$(find "${TMP_DIR}/dmg" -type f -name '*.pkg' -print -quit)"
if [ -z "${PKG}" ]; then
  echo "ERROR: Could not locate *.pkg inside SF-Pro.dmg (Apple DMG layout may have changed)." >&2
  exit 1
fi
7z x -y "${PKG}" -o"${TMP_DIR}/pkg" >/dev/null

PAYLOAD="$(find "${TMP_DIR}/pkg" -type f -name 'Payload*' -print -quit)"
if [ -z "${PAYLOAD}" ]; then
  echo "ERROR: Could not locate Payload archive inside ${PKG}." >&2
  exit 1
fi
7z x -y "${PAYLOAD}" -o"${TMP_DIR}/payload" >/dev/null

# Handle single-stage or double-stage cpio/gzip Payload extraction robustly
if ! find "${TMP_DIR}/payload" -type f -name 'SF-Pro-*.otf' -print -quit | grep -q .; then
  INNER_CPIO="$(find "${TMP_DIR}/payload" -type f -name 'Payload*' -print -quit)"
  if [ -n "${INNER_CPIO}" ]; then
    7z x -y "${INNER_CPIO}" -o"${TMP_DIR}/payload_inner" >/dev/null
  fi
fi

mkdir -p "${DEST}"
INSTALLED=0
for name in \
  SF-Pro-Text-Regular.otf \
  SF-Pro-Text-RegularItalic.otf \
  SF-Pro-Text-Medium.otf \
  SF-Pro-Text-Semibold.otf \
  SF-Pro-Text-SemiboldItalic.otf \
  SF-Pro-Text-Bold.otf \
  SF-Pro-Display-Regular.otf \
  SF-Pro-Display-Medium.otf \
  SF-Pro-Display-Semibold.otf \
  SF-Pro-Display-Bold.otf \
  SF-Pro-Rounded-Regular.otf \
  SF-Pro-Rounded-Medium.otf \
  SF-Pro-Rounded-Semibold.otf \
  SF-Pro-Rounded-Bold.otf; do
  FOUND_FONT="$(find "${TMP_DIR}/payload" "${TMP_DIR}/payload_inner" 2>/dev/null -type f -name "${name}" -print -quit || true)"
  if [ -n "${FOUND_FONT}" ] && [ -f "${FOUND_FONT}" ]; then
    cp -f "${FOUND_FONT}" "${DEST}/${name}"
    INSTALLED=$((INSTALLED + 1))
  fi
done

if [ "${INSTALLED}" -eq 0 ]; then
  echo "ERROR: No expected SF-Pro-*.otf fonts were found after extraction." >&2
  exit 1
fi

if command -v fc-cache >/dev/null 2>&1; then
  fc-cache -f "${DEST}"
fi

echo "==> Installed ${INSTALLED} SF Pro font files to ${DEST}"
ls -lh "${DEST}"
