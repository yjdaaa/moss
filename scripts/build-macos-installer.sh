#!/usr/bin/env bash
# macOS release bundle builder (.app and .dmg).
# Defaults to the ordinary MIT-licensed desktop bundle (--without-voice-sidecar).
# Pass --with-voice-sidecar only when the native-license audit gate passes (or set
# MOSS_ALLOW_UNAUDITED_SIDECAR=1 strictly for non-distributable local QA).
# Does not install, mount disk images, touch user runtime data, or connect to hardware.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "macOS host required" >&2
  exit 1
fi

WITH_SIDECAR=0
for arg in "$@"; do
  case "$arg" in
    --with-voice-sidecar)
      WITH_SIDECAR=1
      ;;
    --without-voice-sidecar)
      WITH_SIDECAR=0
      ;;
    -h|--help)
      echo "Usage: $0 [--with-voice-sidecar|--without-voice-sidecar]"
      echo "Env:   MOSS_MACOS_TARGET=aarch64-apple-darwin|x86_64-apple-darwin|universal-apple-darwin"
      echo "       APPLE_SIGNING_IDENTITY='<Developer ID Application: ...>' (optional; defaults to ad-hoc '-')"
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP="$REPO/apps/desktop/src-tauri"
HELPER_ROOT="$REPO/apps/moss-voice-local"
TARGET_DIR="$REPO/target"

HOST_ARCH="$(uname -m)"
if [[ "${MOSS_MACOS_TARGET:-}" != "" ]]; then
  TRIPLE="$MOSS_MACOS_TARGET"
elif [[ "$HOST_ARCH" == "arm64" ]]; then
  TRIPLE="aarch64-apple-darwin"
else
  TRIPLE="x86_64-apple-darwin"
fi

can_exec_target() {
  local target="$1"
  if [[ "$target" == "universal-apple-darwin" ]]; then
    return 0
  elif [[ "$HOST_ARCH" == "arm64" && "$target" == "aarch64-apple-darwin" ]]; then
    return 0
  elif [[ "$HOST_ARCH" == "x86_64" && "$target" == "x86_64-apple-darwin" ]]; then
    return 0
  fi
  return 1
}

require_file() {
  local path="$1"
  if [[ ! -f "$path" ]]; then
    echo "Missing required file: $path" >&2
    exit 1
  fi
}

copy_new() {
  local from="$1"
  local to="$2"
  require_file "$from"
  mkdir -p "$(dirname "$to")"
  if [[ -e "$to" ]]; then
    echo "Refusing to replace staged file: $to" >&2
    exit 1
  fi
  cp "$from" "$to"
}

if [[ "${MOSS_VERSION_OVERRIDE:-}" != "" ]]; then
  export MOSS_RELEASE_VERSION="$MOSS_VERSION_OVERRIDE"
fi

write_overlay_json() {
  local overlay_path="$1"
  local bin_rel="$2"
  local rel_resource="$3"
  python3 - "$overlay_path" "$bin_rel" "$rel_resource" "${APPLE_SIGNING_IDENTITY:-}" "${MOSS_VERSION_OVERRIDE:-}" <<'PY'
import json, os, sys

overlay_path, bin_rel, rel_resource, signing_id, version_override = sys.argv[1:6]
bundle = {}
if bin_rel and rel_resource:
    bundle["externalBin"] = [bin_rel]
    bundle["resources"] = {f"{rel_resource}/": "licenses/voice-local/"}
# 应用内更新（2026-11-07）：只有提供了签名私钥（发布流水线的仓库密钥）才生成 MOSS.app.tar.gz 与 .sig
if os.environ.get("TAURI_SIGNING_PRIVATE_KEY"):
    bundle["createUpdaterArtifacts"] = True
if signing_id:
    bundle["macOS"] = {
        "signingIdentity": signing_id,
        "hardenedRuntime": True,
    }
payload = {
    "build": {"beforeBuildCommand": ""},
    "bundle": bundle,
}
if version_override:
    payload["version"] = version_override
with open(overlay_path, "w", encoding="utf-8") as fp:
    json.dump(payload, fp, indent=2, ensure_ascii=False)
PY
}

find_fresh_dmg() {
  local dmg_dir="$1"
  local stamp_file="$2"
  python3 - "$dmg_dir" "$stamp_file" <<'PY'
import pathlib, sys

dmg_dir = pathlib.Path(sys.argv[1])
stamp_mtime = pathlib.Path(sys.argv[2]).stat().st_mtime - 5.0
candidates = sorted(
    (p for p in dmg_dir.glob("*.dmg") if p.is_file() and p.stat().st_mtime >= stamp_mtime),
    key=lambda p: p.stat().st_mtime,
    reverse=True,
)
if not candidates:
    raise SystemExit("No fresh .dmg found in " + str(dmg_dir))
print(candidates[0])
PY
}

verify_app_version_override() {
  local app_bundle="$1"
  local expected="${MOSS_VERSION_OVERRIDE:-}"
  if [[ -z "$expected" ]]; then
    return 0
  fi
  python3 - "$app_bundle/Contents/Info.plist" "$expected" <<'PY'
import plistlib, sys

plist_path, expected = sys.argv[1:3]
with open(plist_path, "rb") as fp:
    info = plistlib.load(fp)
actual = str(info.get("CFBundleShortVersionString", "")).strip()
if actual != expected:
    raise SystemExit(f"MOSS.app Info.plist version mismatch: expected {expected!r}, got {actual!r}")
PY
}

verify_prebuilt_universal_binary() {
  local bin_path="$1"
  if [[ ! -x "$bin_path" ]]; then
    echo "Missing executable prebuilt universal binary: $bin_path" >&2
    exit 1
  fi
  local archs
  archs="$(lipo -archs "$bin_path")"
  if [[ " $archs " != *" arm64 "* || " $archs " != *" x86_64 "* ]]; then
    echo "Prebuilt universal binary $bin_path missing arm64/x86_64 slices (got: $archs)" >&2
    exit 1
  fi
}

if [[ "${MOSS_SKIP_FRONTEND_BUILD:-0}" != "1" ]]; then
  pushd "$REPO/frontend" >/dev/null
  npm run build
  popd >/dev/null
fi

if [[ "$WITH_SIDECAR" -eq 0 ]]; then
  BUILD_ID="$(uuidgen | tr '[:upper:]' '[:lower:]' | tr -d '-')"
  RUN_DIR="$TARGET_DIR/nv-bare-$BUILD_ID"
  OVERLAY="$RUN_DIR/overlay.json"
  mkdir -p "$RUN_DIR"
  write_overlay_json "$OVERLAY" "" ""
  STAMP_FILE="$RUN_DIR/.build-started"
  touch "$STAMP_FILE"

  if [[ "${MOSS_MACOS_PREBUILT_UNIVERSAL:-0}" == "1" ]]; then
    if [[ "$TRIPLE" != "universal-apple-darwin" ]]; then
      echo "MOSS_MACOS_PREBUILT_UNIVERSAL=1 requires MOSS_MACOS_TARGET=universal-apple-darwin (got $TRIPLE)" >&2
      exit 1
    fi
    verify_prebuilt_universal_binary "$TARGET_DIR/$TRIPLE/release/moss-desktop"
    pushd "$DESKTOP" >/dev/null
    cargo tauri bundle --target "$TRIPLE" --config "$OVERLAY" --ci
    popd >/dev/null
  else
    pushd "$DESKTOP" >/dev/null
    cargo tauri build --target "$TRIPLE" --config "$OVERLAY"
    popd >/dev/null
  fi

  APP_BUNDLE="$TARGET_DIR/$TRIPLE/release/bundle/macos/MOSS.app"
  APP_DESKTOP="$APP_BUNDLE/Contents/MacOS/moss-desktop"
  test -x "$APP_DESKTOP"
  if [[ -e "$APP_BUNDLE/Contents/MacOS/moss-voice-local" || -e "$APP_BUNDLE/Contents/Resources/licenses/voice-local" ]]; then
    echo "Unexpected unaudited voice sidecar found inside --without-voice-sidecar bundle" >&2
    exit 1
  fi
  verify_app_version_override "$APP_BUNDLE"
  codesign --verify --deep --strict "$APP_BUNDLE"
  DMG_FILE="$(find_fresh_dmg "$TARGET_DIR/$TRIPLE/release/bundle/dmg" "$STAMP_FILE")"
  if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
    UPD_TAR="$TARGET_DIR/$TRIPLE/release/bundle/macos/MOSS.app.tar.gz"
    test -s "$UPD_TAR" && test -s "$UPD_TAR.sig"
  fi
  echo "MACOS_BUNDLE_DONE_WITHOUT_SIDECAR target=$TRIPLE app=$APP_BUNDLE dmg=$DMG_FILE"
  exit 0
fi

SIDECAR_LICENSE_AUDITED=0
if [[ "${MOSS_ALLOW_UNAUDITED_SIDECAR:-0}" != "1" ]]; then
  node "$REPO/scripts/voice-helper/check-sidecar-license-gate.mjs" --platform macos --require-complete
  SIDECAR_LICENSE_AUDITED=1
else
  echo "WARNING: MOSS_ALLOW_UNAUDITED_SIDECAR=1 (internal QA only; NOT for external distribution per docs/developer/safety.md)" >&2
fi

BUILD_ID="$(uuidgen | tr '[:upper:]' '[:lower:]' | tr -d '-')"
REL_RESOURCE="bundle-resources/nv18-$BUILD_ID/voice-local"
RESOURCE="$DESKTOP/$REL_RESOURCE"
SRC="$RESOURCE/source"
BIN_REL="binaries/nv18-$BUILD_ID/moss-voice-local"
BIN="$DESKTOP/binaries/nv18-$BUILD_ID/moss-voice-local-$TRIPLE"
RUN_DIR="$TARGET_DIR/nv18-$BUILD_ID"
OVERLAY="$RUN_DIR/overlay.json"
MANIFEST="$RUN_DIR/release-manifest.json"

for dir in "$RESOURCE" "$RUN_DIR" "$(dirname "$BIN")"; do
  if [[ -e "$dir" ]]; then
    echo "Build staging collision: $dir" >&2
    exit 1
  fi
done
mkdir -p "$RESOURCE" "$RUN_DIR" "$(dirname "$BIN")"

echo "NV18_BUILDING_HELPER ($TRIPLE)"
if [[ "$TRIPLE" == "universal-apple-darwin" ]]; then
  for sub_triple in aarch64-apple-darwin x86_64-apple-darwin; do
    if [[ "${MOSS_MACOS_PREBUILT_UNIVERSAL:-0}" != "1" || ! -s "$TARGET_DIR/$sub_triple/release/moss-voice-local" ]]; then
      cargo build --release --manifest-path "$HELPER_ROOT/Cargo.toml" --target "$sub_triple" --target-dir "$TARGET_DIR"
    fi
    test -s "$TARGET_DIR/$sub_triple/release/moss-voice-local"
    copy_new "$TARGET_DIR/$sub_triple/release/moss-voice-local" "$(dirname "$BIN")/moss-voice-local-$sub_triple"
    chmod 755 "$(dirname "$BIN")/moss-voice-local-$sub_triple"
  done
  lipo -create -output "$BIN" \
    "$TARGET_DIR/aarch64-apple-darwin/release/moss-voice-local" \
    "$TARGET_DIR/x86_64-apple-darwin/release/moss-voice-local"
else
  cargo build --release --manifest-path "$HELPER_ROOT/Cargo.toml" --target "$TRIPLE" --target-dir "$TARGET_DIR"
  HELPER_BIN="$TARGET_DIR/$TRIPLE/release/moss-voice-local"
  test -s "$HELPER_BIN"
  copy_new "$HELPER_BIN" "$BIN"
fi
chmod 755 "$BIN"
if can_exec_target "$TRIPLE"; then
  HELPER_VERSION="$("$BIN" --version)"
  echo "NV18_HELPER_VERSION=$HELPER_VERSION"
fi

# Only NEW unique resource directories are created. Existing workspace files are never overwritten.
for file in Cargo.toml Cargo.lock build.rs COPYING README.md; do
  copy_new "$HELPER_ROOT/$file" "$SRC/apps/moss-voice-local/$file"
done
cp -R "$HELPER_ROOT/src" "$SRC/apps/moss-voice-local/src"
copy_new "$REPO/crates/moss-voice-local-proto/Cargo.toml" "$SRC/crates/moss-voice-local-proto/Cargo.toml"
cp -R "$REPO/crates/moss-voice-local-proto/src" "$SRC/crates/moss-voice-local-proto/src"
copy_new "$REPO/Cargo.lock" "$SRC/Cargo.lock"
for file in COPYING README.md THIRD_PARTY_NOTICES.md; do
  copy_new "$HELPER_ROOT/$file" "$RESOURCE/$file"
done
if [[ -f "$HELPER_ROOT/native-source-evidence.json" ]]; then
  copy_new "$HELPER_ROOT/native-source-evidence.json" "$RESOURCE/native-source-evidence.json"
  if [[ -d "$HELPER_ROOT/native-license-evidence" ]]; then
    cp -R "$HELPER_ROOT/native-license-evidence" "$RESOURCE/native-license-evidence"
  fi
fi
if [[ -f "$HELPER_ROOT/rust-source-evidence.json" ]]; then
  copy_new "$HELPER_ROOT/rust-source-evidence.json" "$RESOURCE/rust-source-evidence.json"
  if [[ -d "$HELPER_ROOT/rust-license-evidence" ]]; then
    cp -R "$HELPER_ROOT/rust-license-evidence" "$RESOURCE/rust-license-evidence"
  fi
fi

write_overlay_json "$OVERLAY" "$BIN_REL" "$REL_RESOURCE"

STAMP_FILE="$RUN_DIR/.build-started"
touch "$STAMP_FILE"

if [[ "${MOSS_MACOS_PREBUILT_UNIVERSAL:-0}" == "1" ]]; then
  if [[ "$TRIPLE" != "universal-apple-darwin" ]]; then
    echo "MOSS_MACOS_PREBUILT_UNIVERSAL=1 requires MOSS_MACOS_TARGET=universal-apple-darwin (got $TRIPLE)" >&2
    exit 1
  fi
  verify_prebuilt_universal_binary "$TARGET_DIR/$TRIPLE/release/moss-desktop"
  pushd "$DESKTOP" >/dev/null
  cargo tauri bundle --target "$TRIPLE" --config "$OVERLAY" --ci
  popd >/dev/null
else
  pushd "$DESKTOP" >/dev/null
  cargo tauri build --target "$TRIPLE" --config "$OVERLAY"
  popd >/dev/null
fi

APP_BUNDLE="$TARGET_DIR/$TRIPLE/release/bundle/macos/MOSS.app"
APP_DESKTOP="$APP_BUNDLE/Contents/MacOS/moss-desktop"
APP_HELPER="$APP_BUNDLE/Contents/MacOS/moss-voice-local"
APP_COPYING="$APP_BUNDLE/Contents/Resources/licenses/voice-local/COPYING"
APP_MAIN_RS="$APP_BUNDLE/Contents/Resources/licenses/voice-local/source/apps/moss-voice-local/src/main.rs"

test -x "$APP_DESKTOP"
test -x "$APP_HELPER"
require_file "$APP_COPYING"
require_file "$APP_MAIN_RS"

verify_app_version_override "$APP_BUNDLE"
if can_exec_target "$TRIPLE"; then
  "$APP_HELPER" --version >/dev/null
fi
codesign --verify --deep --strict "$APP_BUNDLE"

DMG_DIR="$TARGET_DIR/$TRIPLE/release/bundle/dmg"
DMG_FILE="$(find_fresh_dmg "$DMG_DIR" "$STAMP_FILE")"

python3 - "$REPO" "$DESKTOP" "$SRC" "$APP_DESKTOP" "$APP_HELPER" "$DMG_FILE" "$MANIFEST" "$TRIPLE" "${MOSS_VERSION_OVERRIDE:-}" "$SIDECAR_LICENSE_AUDITED" <<'PY'
import datetime, hashlib, json, pathlib, re, sys

repo = pathlib.Path(sys.argv[1])
desktop = pathlib.Path(sys.argv[2])
src = pathlib.Path(sys.argv[3])
app_desktop = pathlib.Path(sys.argv[4])
app_helper = pathlib.Path(sys.argv[5])
dmg_file = pathlib.Path(sys.argv[6])
manifest = pathlib.Path(sys.argv[7])
triple = sys.argv[8]
version_override = sys.argv[9]
license_audited = sys.argv[10] == "1"

def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fp:
        for chunk in iter(lambda: fp.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

def file_meta(path: pathlib.Path) -> dict:
    return {
        "name": path.name,
        "bytes": path.stat().st_size,
        "sha256": sha256_file(path),
    }

proto_src = (repo / "crates/moss-voice-local-proto/src/lib.rs").read_text(encoding="utf-8")
db_src = (repo / "crates/laser-runtime/src/db/mod.rs").read_text(encoding="utf-8")
proto_match = re.search(r"pub const PROTOCOL_VERSION:\s*u32\s*=\s*(\d+)", proto_src)
schema_match = re.search(r"pub const SCHEMA_VERSION:\s*i64\s*=\s*(\d+)", db_src)
if not proto_match or not schema_match:
    raise SystemExit("Cannot verify protocol or schema version")

hash_lines = []
for item in sorted((p for p in src.rglob("*") if p.is_file()), key=lambda p: str(p)):
    rel = item.relative_to(src).as_posix()
    hash_lines.append(f"{rel}={sha256_file(item)}")
source_hash = hashlib.sha256("\n".join(hash_lines).encode("utf-8")).hexdigest()

tauri_conf = json.loads((desktop / "tauri.conf.json").read_text(encoding="utf-8"))
release = {
    "product_version": version_override or tauri_conf["version"],
    "target": triple,
    "helper_protocol": int(proto_match.group(1)),
    "db_schema": int(schema_match.group(1)),
    "source_tree_sha256": source_hash,
    "generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "files": {
        "desktop": file_meta(app_desktop),
        "helper": file_meta(app_helper),
        "installer": file_meta(dmg_file),
    },
    "distributable": license_audited,
    "validation": (
        "built_codesign_verified_license_audited_not_installed_or_notarized"
        if license_audited
        else "internal_qa_only_unaudited_not_for_distribution"
    ),
}
manifest.write_text(json.dumps(release, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
print("NV18_APP=" + str(app_desktop.parent.parent.parent))
print("NV18_BUNDLE=" + str(dmg_file))
print("NV18_MANIFEST=" + str(manifest))
print("NV18_DMG_SHA256=" + release["files"]["installer"]["sha256"])
print("NV18_SOURCE_TREE_SHA256=" + source_hash)
PY

echo "MACOS_SIDECAR_BUNDLE_DONE target=$TRIPLE staging=$RUN_DIR"
