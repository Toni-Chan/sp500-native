#!/usr/bin/env bash
# Build & package SP500 Native for macOS (Apple Silicon, Intel, or Universal).
#
# Requires only Rust/Cargo and standard macOS Command Line Tools (codesign, hdiutil, lipo, shasum).
# No Node.js or cargo-tauri installation is needed.
#
# Usage:
#   ./scripts/build-macos.sh                      # Native host arch (.app + .dmg + CLI tarball)
#   ./scripts/build-macos.sh --universal          # Universal binary (arm64 + x86_64) via lipo
#   ./scripts/build-macos.sh --target aarch64-apple-darwin
#   ./scripts/build-macos.sh --sign-identity "Developer ID Application: ..."
#   ./scripts/build-macos.sh --skip-dmg           # Build .app and CLI tarball only
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI_DIR="$ROOT_DIR/desktop/src-tauri"
TAURI_MANIFEST="$TAURI_DIR/Cargo.toml"

PRODUCT_NAME="SP500 Native"
BUNDLE_ID="io.sp500native.desktop"
MIN_MACOS="11.0"
APP_BIN_NAME="sp500-desktop"
CLI_BIN_NAME="sp500-probe"

VERSION="$(awk -F'"' '/^version = / { print $2; exit }' "$TAURI_MANIFEST")"
TAG="${SP500_RELEASE_TAG:-v${VERSION}}"

UNIVERSAL=0
TARGET_TRIPLE=""
SIGN_IDENTITY="-"
SKIP_DMG=0
OUT_DIR="$ROOT_DIR/dist"

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

Options:
  --universal                 Build both aarch64-apple-darwin and x86_64-apple-darwin and merge with lipo
  --target <triple>           Build a specific Rust target (e.g. aarch64-apple-darwin, x86_64-apple-darwin)
  --sign-identity <identity>  codesign identity (default: "-" for ad-hoc signing)
  --out-dir <dir>             Output directory (default: dist/)
  --skip-dmg                  Skip creating the .dmg disk image
  -h, --help                  Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --universal)
      UNIVERSAL=1
      shift
      ;;
    --target)
      TARGET_TRIPLE="${2:-}"
      [[ -n "$TARGET_TRIPLE" ]] || { echo "error: --target requires a value" >&2; exit 2; }
      shift 2
      ;;
    --sign-identity)
      SIGN_IDENTITY="${2:-}"
      [[ -n "$SIGN_IDENTITY" ]] || { echo "error: --sign-identity requires a value" >&2; exit 2; }
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:-}"
      [[ -n "$OUT_DIR" ]] || { echo "error: --out-dir requires a value" >&2; exit 2; }
      shift 2
      ;;
    --skip-dmg)
      SKIP_DMG=1
      shift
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

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: build-macos.sh must be run on macOS (Darwin)." >&2
  exit 1
fi

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$MIN_MACOS}"

build_pair_for_target() {
  local triple="$1"
  echo "==> Building ${APP_BIN_NAME} and ${CLI_BIN_NAME} for ${triple} (release)..."
  cargo build --manifest-path "$TAURI_MANIFEST" --release --target "$triple" --bin "$APP_BIN_NAME"
  cargo build --manifest-path "$TAURI_MANIFEST" --release --target "$triple" -p sp500-core --bin "$CLI_BIN_NAME"
}

mkdir -p "$OUT_DIR"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/sp500-macos-build.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

if [[ "$UNIVERSAL" -eq 1 ]]; then
  ARCH_LABEL="universal"
  build_pair_for_target "aarch64-apple-darwin"
  build_pair_for_target "x86_64-apple-darwin"

  DESKTOP_BIN="$WORK_DIR/${APP_BIN_NAME}"
  PROBE_BIN="$WORK_DIR/${CLI_BIN_NAME}"

  echo "==> Creating universal binaries with lipo..."
  lipo -create \
    "$TAURI_DIR/target/aarch64-apple-darwin/release/${APP_BIN_NAME}" \
    "$TAURI_DIR/target/x86_64-apple-darwin/release/${APP_BIN_NAME}" \
    -output "$DESKTOP_BIN"
  lipo -create \
    "$TAURI_DIR/target/aarch64-apple-darwin/release/${CLI_BIN_NAME}" \
    "$TAURI_DIR/target/x86_64-apple-darwin/release/${CLI_BIN_NAME}" \
    -output "$PROBE_BIN"
  chmod +x "$DESKTOP_BIN" "$PROBE_BIN"
elif [[ -n "$TARGET_TRIPLE" ]]; then
  case "$TARGET_TRIPLE" in
    aarch64-apple-darwin) ARCH_LABEL="arm64" ;;
    x86_64-apple-darwin)  ARCH_LABEL="x64" ;;
    *)                    ARCH_LABEL="$TARGET_TRIPLE" ;;
  esac
  build_pair_for_target "$TARGET_TRIPLE"
  DESKTOP_BIN="$TAURI_DIR/target/${TARGET_TRIPLE}/release/${APP_BIN_NAME}"
  PROBE_BIN="$TAURI_DIR/target/${TARGET_TRIPLE}/release/${CLI_BIN_NAME}"
else
  HOST_ARCH="$(uname -m)"
  if [[ "$HOST_ARCH" == "arm64" ]]; then
    ARCH_LABEL="arm64"
  else
    ARCH_LABEL="x64"
  fi
  echo "==> Building ${APP_BIN_NAME} and ${CLI_BIN_NAME} for host (${HOST_ARCH}, release)..."
  cargo build --manifest-path "$TAURI_MANIFEST" --release --bin "$APP_BIN_NAME"
  cargo build --manifest-path "$TAURI_MANIFEST" --release -p sp500-core --bin "$CLI_BIN_NAME"
  DESKTOP_BIN="$TAURI_DIR/target/release/${APP_BIN_NAME}"
  PROBE_BIN="$TAURI_DIR/target/release/${CLI_BIN_NAME}"
fi

# Assemble .app bundle
APP_BUNDLE="$OUT_DIR/${PRODUCT_NAME}.app"
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$DESKTOP_BIN" "$APP_BUNDLE/Contents/MacOS/${APP_BIN_NAME}"
cp "$PROBE_BIN" "$APP_BUNDLE/Contents/MacOS/${CLI_BIN_NAME}"
cp "$TAURI_DIR/icons/icon.icns" "$APP_BUNDLE/Contents/Resources/icon.icns"
chmod +x "$APP_BUNDLE/Contents/MacOS/${APP_BIN_NAME}" "$APP_BUNDLE/Contents/MacOS/${CLI_BIN_NAME}"

cat > "$APP_BUNDLE/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>English</string>
  <key>CFBundleDisplayName</key>
  <string>${PRODUCT_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>${APP_BIN_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${PRODUCT_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.photography</string>
  <key>LSMinimumSystemVersion</key>
  <string>${MIN_MACOS}</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
  <key>NSHumanReadableCopyright</key>
  <string>MITNC-1.0 License (LicenseRef-MITNC-1.0) — SP500 Native</string>
</dict>
</plist>
EOF

echo "==> Signing ${APP_BUNDLE} (identity: ${SIGN_IDENTITY})..."
if [[ "$SIGN_IDENTITY" == "-" ]]; then
  codesign --force --deep --sign - "$APP_BUNDLE"
else
  codesign --force --deep --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP_BUNDLE"
fi
codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"

# Assemble portable macOS archive (.tar.gz) with .app + CLI + docs
STAGE_NAME="SP500-Native-${TAG}-macos-${ARCH_LABEL}"
STAGE_DIR="$WORK_DIR/${STAGE_NAME}"
mkdir -p "$STAGE_DIR"
cp -R "$APP_BUNDLE" "$STAGE_DIR/"
cp "$PROBE_BIN" "$STAGE_DIR/${CLI_BIN_NAME}"
cp "$ROOT_DIR/README.md" "$ROOT_DIR/CHANGELOG.md" "$ROOT_DIR/LICENSE" "$STAGE_DIR/"

TAR_PATH="$OUT_DIR/${STAGE_NAME}.tar.gz"
echo "==> Creating portable archive ${TAR_PATH}..."
tar -czf "$TAR_PATH" -C "$WORK_DIR" "$STAGE_NAME"

ARTIFACTS=("$TAR_PATH")

# Create compressed drag-to-Applications DMG
if [[ "$SKIP_DMG" -eq 0 ]]; then
  DMG_STAGE="$WORK_DIR/dmg-root"
  mkdir -p "$DMG_STAGE"
  cp -R "$APP_BUNDLE" "$DMG_STAGE/"
  ln -s /Applications "$DMG_STAGE/Applications"
  cp "$PROBE_BIN" "$DMG_STAGE/${CLI_BIN_NAME}"
  cp "$ROOT_DIR/README.md" "$ROOT_DIR/CHANGELOG.md" "$ROOT_DIR/LICENSE" "$DMG_STAGE/"

  DMG_PATH="$OUT_DIR/${STAGE_NAME}.dmg"
  rm -f "$DMG_PATH"
  echo "==> Creating disk image ${DMG_PATH}..."
  hdiutil create \
    -volname "${PRODUCT_NAME} ${TAG}" \
    -srcfolder "$DMG_STAGE" \
    -ov \
    -format UDZO \
    "$DMG_PATH"
  ARTIFACTS+=("$DMG_PATH")
fi

# Generate SHA256SUMS
SUMS_PATH="$OUT_DIR/SHA256SUMS-macos-${ARCH_LABEL}.txt"
echo "==> Generating ${SUMS_PATH}..."
(
  cd "$OUT_DIR"
  BASENAMES=()
  for f in "${ARTIFACTS[@]}"; do
    BASENAMES+=("$(basename "$f")")
  done
  shasum -a 256 "${BASENAMES[@]}" > "$SUMS_PATH"
)

echo ""
echo "Done! macOS artifacts in ${OUT_DIR}:"
ls -lh "$APP_BUNDLE" "${ARTIFACTS[@]}" "$SUMS_PATH"
cat "$SUMS_PATH"
