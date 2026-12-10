#!/usr/bin/env bash
# Install official Apple SF Pro fonts locally into ~/.local/share/fonts/SFPro
# For personal, non-commercial use only (downloads directly from Apple Developer Resources).
set -euo pipefail

DEST="${HOME}/.local/share/fonts/SFPro"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

if ! command -v 7z >/dev/null 2>&1; then
  echo "ERROR: '7z' (p7zip-full) is required to extract SF-Pro.dmg. Install via: sudo apt-get install -y p7zip-full" >&2
  exit 1
fi

echo "==> Downloading official Apple SF-Pro.dmg..."
curl -fL "https://devimages-cdn.apple.com/design/resources/download/SF-Pro.dmg" -o "${TMP_DIR}/SF-Pro.dmg"

echo "==> Extracting SF Pro Text, Display & Rounded weights..."
7z x -y "${TMP_DIR}/SF-Pro.dmg" -o"${TMP_DIR}/dmg" >/dev/null
PKG="$(find "${TMP_DIR}/dmg" -name '*.pkg' | head -n 1)"
7z x -y "${PKG}" -o"${TMP_DIR}/pkg" >/dev/null
PAYLOAD="$(find "${TMP_DIR}/pkg" -name 'Payload*' | head -n 1)"
7z x -y "${PAYLOAD}" -o"${TMP_DIR}/payload" >/dev/null

mkdir -p "${DEST}"
SRC="$(find "${TMP_DIR}/payload" -type d -name 'Fonts' | head -n 1)"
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
  if [ -f "${SRC}/${name}" ]; then
    cp -f "${SRC}/${name}" "${DEST}/${name}"
  fi
done

if command -v fc-cache >/dev/null 2>&1; then
  fc-cache -f "${DEST}"
fi

echo "==> Installed SF Pro fonts to ${DEST}"
ls -lh "${DEST}"
