#!/usr/bin/env sh
# Install a standalone lipan-bridge release archive on Linux or macOS.
# Supports --dry-run (no download or writes) and --from-archive for offline installs.
set -eu

VERSION=""
TARGET=""
INSTALL_DIR="${LIPAN_BRIDGE_INSTALL_DIR:-$HOME/.local/bin}"
REPO="${LIPAN_BRIDGE_REPO:-tui-lipan/tui-lipan}"
FROM_ARCHIVE=""
CHECKSUMS=""
DRY_RUN=0

usage() {
  cat <<'EOF'
Usage: install-binary.sh [options]

Options:
  --version X.Y.Z        Version to install (defaults to sibling Cargo.toml if present)
  --target TRIPLE        Override detected Rust target triple
  --dir PATH             Destination directory (default: $HOME/.local/bin)
  --repo OWNER/REPO      GitHub repository for release downloads (default: tui-lipan/tui-lipan)
  --from-archive PATH    Install from a local .tar.gz archive instead of downloading
  --checksums PATH       Optional local SHA256SUMS.txt to verify --from-archive
  --dry-run              Print resolved URLs and install paths without downloading or writing
  -h, --help             Show this message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) VERSION="$2"; shift 2 ;;
    --target) TARGET="$2"; shift 2 ;;
    --dir) INSTALL_DIR="$2"; shift 2 ;;
    --repo) REPO="$2"; shift 2 ;;
    --from-archive) FROM_ARCHIVE="$2"; shift 2 ;;
    --checksums) CHECKSUMS="$2"; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "install-binary.sh: unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -z "$VERSION" ] && [ -f "$SCRIPT_DIR/../Cargo.toml" ]; then
  VERSION=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$SCRIPT_DIR/../Cargo.toml" | head -n 1)
fi
if [ -z "$VERSION" ]; then
  echo "install-binary.sh: --version is required outside a checkout" >&2
  exit 2
fi

if [ -z "$TARGET" ]; then
  os=$(uname -s)
  arch=$(uname -m)
  case "$os:$arch" in
    Linux:x86_64|Linux:amd64) TARGET="x86_64-unknown-linux-gnu" ;;
    Linux:aarch64|Linux:arm64) TARGET="aarch64-unknown-linux-gnu" ;;
    Darwin:x86_64) TARGET="x86_64-apple-darwin" ;;
    Darwin:arm64|Darwin:aarch64) TARGET="aarch64-apple-darwin" ;;
    *) echo "install-binary.sh: unsupported platform $os/$arch (pass --target)" >&2; exit 1 ;;
  esac
fi

ARCHIVE_NAME="lipan-bridge-v${VERSION}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/lipan-bridge-v${VERSION}"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE_NAME}"
CHECKSUMS_URL="${BASE_URL}/SHA256SUMS.txt"
DEST="${INSTALL_DIR}/lipan-bridge"

verify_sha256() {
  archive_path="$1"
  sums_path="$2"
  archive_name=${archive_path##*/}
  expected=$(awk -v name="$archive_name" '$2 == name { print $1 }' "$sums_path" | head -n 1)
  if [ -z "$expected" ]; then
    echo "install-binary.sh: ${archive_name} not listed in ${sums_path}" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$archive_path" | awk '{ print $1 }')
  elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$archive_path" | awk '{ print $1 }')
  else
    echo "install-binary.sh: need sha256sum or shasum to verify download" >&2
    exit 1
  fi
  if [ "$actual" != "$expected" ]; then
    echo "install-binary.sh: checksum mismatch for ${ARCHIVE_NAME}" >&2
    exit 1
  fi
}

if [ "$DRY_RUN" -eq 1 ]; then
  echo "version: ${VERSION}"
  echo "target: ${TARGET}"
  if [ -n "$FROM_ARCHIVE" ]; then
    echo "source: ${FROM_ARCHIVE}"
  else
    echo "archive_url: ${ARCHIVE_URL}"
    echo "checksums_url: ${CHECKSUMS_URL}"
  fi
  echo "destination: ${DEST}"
  exit 0
fi

TMP_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

if [ -n "$FROM_ARCHIVE" ]; then
  ARCHIVE_PATH="$FROM_ARCHIVE"
  if [ -n "$CHECKSUMS" ]; then
    verify_sha256 "$ARCHIVE_PATH" "$CHECKSUMS"
  fi
else
  ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
  SUMS_PATH="${TMP_DIR}/SHA256SUMS.txt"
  curl -fsSL "$ARCHIVE_URL" -o "$ARCHIVE_PATH"
  curl -fsSL "$CHECKSUMS_URL" -o "$SUMS_PATH"
  verify_sha256 "$ARCHIVE_PATH" "$SUMS_PATH"
fi

tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR" lipan-bridge
# Validate before touching an existing installation. A local archive may
# target a different architecture or contain an older protocol version.
candidate=$("$TMP_DIR/lipan-bridge" --version)
expected_version="lipan-bridge ${VERSION}"
if [ "$candidate" != "$expected_version" ]; then
  echo "install-binary.sh: archive contains '${candidate}', expected '${expected_version}'" >&2
  exit 1
fi
mkdir -p "$INSTALL_DIR"
install -m 0755 "$TMP_DIR/lipan-bridge" "$DEST"
echo "installed ${candidate} -> ${DEST}"
