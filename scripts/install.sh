#!/bin/sh
# Phencord cross-platform installer for macOS (arm64 + Intel x86_64) and Linux (x86_64 + arm64).
set -eu

REPO="${PHENCORD_REPO:-aerosstube/phencord}"
case "$REPO" in
  ""|*/*/*|/*|*/|*[!A-Za-z0-9._/-]*)
    echo "Invalid PHENCORD_REPO: $REPO" >&2
    exit 1
    ;;
  */*)
    REPO_OWNER="${REPO%%/*}"
    REPO_NAME="${REPO#*/}"
    case "$REPO_OWNER" in ""|.|..) echo "Invalid PHENCORD_REPO: $REPO" >&2; exit 1 ;; esac
    case "$REPO_NAME" in ""|.|..) echo "Invalid PHENCORD_REPO: $REPO" >&2; exit 1 ;; esac
    ;;
  *)
    echo "Invalid PHENCORD_REPO: $REPO" >&2
    exit 1
    ;;
esac

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin) ASSET="Phencord-macos-universal.tar.gz" ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64) ASSET="phencord-linux-x86_64.tar.gz" ;;
      aarch64|arm64) ASSET="phencord-linux-aarch64.tar.gz" ;;
      *) echo "Unsupported Linux arch: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *) echo "Unsupported OS: $OS (use install.ps1 on Windows)" >&2; exit 1 ;;
esac

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

CHANNEL="${PHENCORD_CHANNEL:-stable}"
case "$CHANNEL" in
  stable)
    BASE="https://github.com/$REPO/releases/latest/download"
    ;;
  nightly)
    BASE="https://github.com/$REPO/releases/download/nightly"
    ;;
  beta)
    TAG="$(curl --proto '=https' --tlsv1.2 -fsSL -H 'Accept: application/vnd.github+json' \
      "https://api.github.com/repos/$REPO/releases?per_page=30" | \
      grep -oE '"tag_name"[[:space:]]*:[[:space:]]*"[^"]+"' | \
      sed -E 's/.*"([^"]+)"$/\1/' | \
      grep -E '^v[0-9]+\.[0-9]+\.[0-9]+' | \
      head -n 1 || true)"
    if [ -z "$TAG" ]; then
      echo "No published beta/stable SemVer release found in $REPO" >&2
      exit 1
    fi
    BASE="https://github.com/$REPO/releases/download/$TAG"
    ;;
  *)
    echo "Invalid PHENCORD_CHANNEL: $CHANNEL (expected stable, beta, or nightly)" >&2
    exit 1
    ;;
esac

echo "Downloading $ASSET ($CHANNEL) and checksums.sha256..."
curl --proto '=https' --tlsv1.2 -fsSL "$BASE/$ASSET" -o "$TMP/$ASSET"
curl --proto '=https' --tlsv1.2 -fsSL "$BASE/checksums.sha256" -o "$TMP/checksums.sha256"

EXPECTED="$(awk -v asset="$ASSET" '{
  name = $2
  sub(/^\*/, "", name)
  if (NF == 2 && name == asset && length($1) == 64 && $1 ~ /^[0-9a-fA-F]+$/) {
    print tolower($1)
    exit
  }
}' "$TMP/checksums.sha256")"
if [ -z "$EXPECTED" ]; then
  echo "Checksum for $ASSET not found in checksums.sha256" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "$TMP/$ASSET" | awk '{print tolower($1)}')"
else
  ACTUAL="$(shasum -a 256 "$TMP/$ASSET" | awk '{print tolower($1)}')"
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "SHA-256 mismatch! Expected $EXPECTED, got $ACTUAL" >&2
  exit 1
fi

EXTRACT="$TMP/extract"
mkdir -p "$EXTRACT"
tar -xzf "$TMP/$ASSET" -C "$EXTRACT"

if [ "$OS" = "Darwin" ]; then
  if [ ! -d "$EXTRACT/Phencord.app" ]; then
    echo "Extracted archive does not contain Phencord.app" >&2
    exit 1
  fi
  DEST="/Applications/Phencord.app"
  [ -w /Applications ] || DEST="$HOME/Applications/Phencord.app"
  mkdir -p "$(dirname "$DEST")"
  rm -rf "$DEST"
  mv "$EXTRACT/Phencord.app" "$DEST"
  xattr -cr "$DEST" 2>/dev/null || true
  echo "Installed $DEST"
else
  if [ ! -f "$EXTRACT/phencord" ] || [ ! -f "$EXTRACT/libphencord.so" ]; then
    echo "Extracted archive is missing phencord or libphencord.so" >&2
    exit 1
  fi
  DEST="$HOME/.local/opt/phencord"
  mkdir -p "$DEST"
  cp "$EXTRACT/phencord" "$EXTRACT/libphencord.so" "$DEST/"
  chmod +x "$DEST/phencord"
  "$DEST/phencord" init
  echo "Installed Phencord to $DEST"
fi
