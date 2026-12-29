#!/usr/bin/env bash
# macOS counterpart of scripts/quick-update-desktop.ps1 (2026-11-05):
# fast official release build of moss-desktop (cargo tauri build --no-bundle, no .app/.dmg packaging)
# and in-place patch of an existing MOSS.app without rebuilding the installer.
# Never kills a running MOSS (preserves I-7 emergency-stop shutdown order): new files are written next
# to the old ones and atomically renamed over them, so a running MOSS keeps its old inode until reopened.
# Usage:
#   bash scripts/quick-update-desktop.sh [--build-only] [--install-dir <path/to/MOSS.app>]
#       [--with-voice-helper] [--with-host] [--skip-host-build] [--launch] [--skip-cache-sweep]
#       [--dry-run] [--version X.Y.Z]
# Pure ASCII. Does not touch ~/Library/Application Support/moss, hardware, or the network.
# Speed (2026-12-11): release builds here are incremental (CARGO_PROFILE_RELEASE_INCREMENTAL=true, local
# only; installers and CI keep the default release profile), and the frontend build is skipped when
# frontend/dist is newer than every frontend source (set MOSS_FORCE_FRONTEND_BUILD=1 to always rebuild).
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "[MOSS QuickUpdate] macOS host required (use quick-update-desktop.ps1 on Windows)" >&2
  exit 1
fi

BUILD_ONLY=0
INSTALL_DIR=""
WITH_HELPER=0
WITH_HOST=0
SKIP_HOST_BUILD=0
LAUNCH=0
SKIP_SWEEP=0
DRY_RUN=0
VERSION_OVERRIDE=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --build-only) BUILD_ONLY=1 ;;
    --install-dir) INSTALL_DIR="${2:-}"; shift ;;
    --with-voice-helper) WITH_HELPER=1 ;;
    --with-host) WITH_HOST=1 ;;
    --skip-host-build) SKIP_HOST_BUILD=1 ;;
    --launch) LAUNCH=1 ;;
    --skip-cache-sweep) SKIP_SWEEP=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --version) VERSION_OVERRIDE="${2:-}"; shift ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI_DIR="$REPO/apps/desktop/src-tauri"
HELPER_MANIFEST="$REPO/apps/moss-voice-local/Cargo.toml"
PROTO_SOURCE="$REPO/crates/moss-voice-local-proto/src/lib.rs"
RELEASE_BIN="$REPO/target/release/moss-desktop"
HOST_BIN="$REPO/target/release/moss-host"
HELPER_BUILT="$REPO/target/release/moss-voice-local"

log() { printf '[MOSS QuickUpdate] %s\n' "$*"; }
run() { if [[ "$DRY_RUN" -eq 1 ]]; then log "DRY RUN: $*"; else "$@"; fi; }

sha256() { shasum -a 256 "$1" | awk '{print $1}'; }

# Match the executable path only (ps comm), never argv: argv matching gives false positives for any
# process whose arguments merely mention the bundle path (codesign, cp, shasum ...).
# Exclude hidden Agent supervisor processes (`--moss-agent-supervisor`), which reuse moss-desktop
# without opening a GUI or taking the runtime lock.
# No `grep -q`: with pipefail an early grep exit makes ps die of SIGPIPE and the check would read "not running".
moss_running() {
  ps -axo comm= | grep -E '/MOSS\.app/Contents/MacOS/moss-desktop$' >/dev/null || return 1
  local pids pid args
  pids="$(ps -axo pid=,comm= | awk '/\/MOSS\.app\/Contents\/MacOS\/moss-desktop$/ { print $1 }')"
  for pid in $pids; do
    args="$(ps -p "$pid" -o args= 2>/dev/null || true)"
    case "$args" in
      *--moss-agent-supervisor*) continue ;;
      *"/MOSS.app/Contents/MacOS/moss-desktop"*) return 0 ;;
    esac
  done
  return 1
}

expected_protocol() {
  sed -n 's/.*pub const PROTOCOL_VERSION: *u32 *= *\([0-9][0-9]*\);.*/\1/p' "$PROTO_SOURCE" | head -1
}

binary_protocol() {
  local bin="$1"
  [[ -x "$bin" ]] || { echo "-1"; return; }
  local out
  out="$("$bin" --version 2>/dev/null || true)"
  if [[ "$out" =~ \(protocol\ ([0-9]+) ]]; then echo "${BASH_REMATCH[1]}"; else echo "-1"; fi
}

resolve_app() {
  if [[ -n "$INSTALL_DIR" ]]; then
    [[ -x "$INSTALL_DIR/Contents/MacOS/moss-desktop" ]] || {
      echo "Refusing to patch '$INSTALL_DIR': Contents/MacOS/moss-desktop not found." >&2; exit 1; }
    (cd "$INSTALL_DIR" && pwd)
    return
  fi
  local cand
  for cand in "/Applications/MOSS.app" "$HOME/Applications/MOSS.app"; do
    if [[ -x "$cand/Contents/MacOS/moss-desktop" ]]; then echo "$cand"; return; fi
  done
  echo ""
}

# Atomically replace $dst with $src: copy to a temp file in the same directory, ad-hoc sign it, then rename.
# A running process keeps the old (now unlinked) inode, so MOSS is never interrupted.
replace_binary() {
  local src="$1" dst="$2"
  local src_hash
  src_hash="$(sha256 "$src")"
  if [[ -f "$dst" && "$(sha256 "$dst")" == "$src_hash" ]]; then
    return 1
  fi
  local tmp="$dst.new-$$"
  run cp "$src" "$tmp"
  run chmod 755 "$tmp"
  run codesign --force --sign - "$tmp"
  run mv -f "$tmp" "$dst"
  return 0
}

APP=""
if [[ "$BUILD_ONLY" -eq 0 ]]; then
  APP="$(resolve_app)"
fi

CONF_VERSION="$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$TAURI_DIR/tauri.conf.json" | head -1)"

newer_three_part_version() {
  local cand="$1" base="$2"
  [[ "$cand" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || return 1
  local c1="${BASH_REMATCH[1]}" c2="${BASH_REMATCH[2]}" c3="${BASH_REMATCH[3]}"
  [[ "$base" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || return 0
  local b1="${BASH_REMATCH[1]}" b2="${BASH_REMATCH[2]}" b3="${BASH_REMATCH[3]}"
  if (( 10#$c1 != 10#$b1 )); then (( 10#$c1 > 10#$b1 )); return; fi
  if (( 10#$c2 != 10#$b2 )); then (( 10#$c2 > 10#$b2 )); return; fi
  (( 10#$c3 > 10#$b3 ))
}

resolve_effective_version() {
  local explicit="${1#v}"
  if [[ -n "$explicit" ]]; then
    if [[ ! "$explicit" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]; then
      echo "Invalid version: $1" >&2
      exit 2
    fi
    echo "$explicit"
    return
  fi
  local best="$CONF_VERSION"
  if [[ -n "$APP" ]]; then
    local app_ver
    app_ver="$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist" 2>/dev/null || true)"
    if newer_three_part_version "$app_ver" "$best"; then
      best="$app_ver"
    fi
  fi
  local tag tag_ver
  while IFS= read -r tag; do
    if [[ "$tag" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
      tag_ver="${BASH_REMATCH[1]}"
      if newer_three_part_version "$tag_ver" "$best"; then
        best="$tag_ver"
      fi
      break
    fi
  done < <(git -C "$REPO" tag --list 'v[0-9]*.[0-9]*.[0-9]*' --sort=-v:refname 2>/dev/null || true)
  echo "$best"
}

# 2026-11-14 n94: Built-in voice Opus codec uses bundled libopus (compiled from C source) and requires CMake.
if ! command -v cmake >/dev/null 2>&1 && [[ -z "${CMAKE:-}" ]]; then
  echo "CMake not found: required to build libopus for the built-in voice service. Install it with \"brew install cmake\"." >&2
  exit 1
fi

EFFECTIVE_VERSION="$(resolve_effective_version "$VERSION_OVERRIDE")"
if [[ -n "$EFFECTIVE_VERSION" && "$EFFECTIVE_VERSION" != "$CONF_VERSION" ]]; then
  export MOSS_RELEASE_VERSION="$EFFECTIVE_VERSION"
  log "Embedding release version $EFFECTIVE_VERSION ..."
else
  unset MOSS_RELEASE_VERSION
  if [[ -n "$EFFECTIVE_VERSION" ]]; then
    log "Using workspace release version $EFFECTIVE_VERSION ..."
  fi
fi

# Local-only incremental release: shares artifacts with verify.mjs's E2E moss-host build (same env).
export CARGO_PROFILE_RELEASE_INCREMENTAL="${CARGO_PROFILE_RELEASE_INCREMENTAL:-true}"
# Align MACOSX_DEPLOYMENT_TARGET with tauri.conf.json bundle.macOS.minimumSystemVersion so
# moss-host, fallback moss-desktop, and cargo-tauri do not invalidate shared cc-crate fingerprints
# (ring, aws-lc-sys, libsqlite3-sys).
MACOS_MIN_VER="$(sed -n 's/.*"minimumSystemVersion"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$TAURI_DIR/tauri.conf.json" | head -1)"
if [[ -n "$MACOS_MIN_VER" ]]; then
  export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$MACOS_MIN_VER}"
fi

# frontend/dist counts as fresh when its index.html is newer than every input Vite reads.
frontend_dist_fresh() {
  local stamp="$REPO/frontend/dist/index.html"
  [[ -f "$stamp" ]] || return 1
  [[ "${MOSS_FORCE_FRONTEND_BUILD:-0}" != "1" ]] || return 1
  local inputs=("$REPO/frontend/src" "$REPO/frontend/index.html" "$REPO/frontend/package.json" "$REPO/frontend/package-lock.json")
  [[ -d "$REPO/frontend/public" ]] && inputs+=("$REPO/frontend/public")
  local cfg
  for cfg in "$REPO"/frontend/vite.config.*; do [[ -e "$cfg" ]] && inputs+=("$cfg"); done
  [[ -z "$(find "${inputs[@]}" -newer "$stamp" -print -quit 2>/dev/null)" ]]
}

EXPECTED_PROTO="$(expected_protocol)"
[[ -n "$EXPECTED_PROTO" ]] || { echo "Unable to parse PROTOCOL_VERSION from $PROTO_SOURCE" >&2; exit 1; }

# Voice helper: reuse the installed or previously built helper when its protocol matches; otherwise rebuild.
HELPER_SOURCE=""
if [[ "$WITH_HELPER" -eq 0 ]]; then
  for cand in "${APP:+$APP/Contents/MacOS/moss-voice-local}" "$HELPER_BUILT"; do
    [[ -n "$cand" ]] || continue
    if [[ "$(binary_protocol "$cand")" == "$EXPECTED_PROTO" ]]; then HELPER_SOURCE="$cand"; break; fi
  done
fi
if [[ "$WITH_HELPER" -eq 1 || -z "$HELPER_SOURCE" ]]; then
  log "Building release moss-voice-local (protocol $EXPECTED_PROTO) ..."
  run cargo build --release --manifest-path "$HELPER_MANIFEST" --target-dir "$REPO/target"
  if [[ "$DRY_RUN" -eq 0 && "$(binary_protocol "$HELPER_BUILT")" != "$EXPECTED_PROTO" ]]; then
    echo "Built helper protocol mismatch at $HELPER_BUILT (expected $EXPECTED_PROTO)" >&2; exit 1
  fi
  HELPER_SOURCE="$HELPER_BUILT"
fi

STARTED_AT="$(date +%s)"
log "Running cargo tauri build --no-bundle (frontend/dist + release moss-desktop, skips .app/.dmg packaging) ..."
DIST_FRESH=0
if frontend_dist_fresh; then
  DIST_FRESH=1
  log "frontend/dist is newer than all frontend sources; skipping npm run build"
fi
if cargo tauri --version >/dev/null 2>&1; then
  # One --config merge patch: optional version override, and null drops beforeBuildCommand when dist is fresh.
  TAURI_PATCH=()
  if [[ -n "$EFFECTIVE_VERSION" && "$EFFECTIVE_VERSION" != "$CONF_VERSION" ]]; then
    TAURI_PATCH+=("\"version\":\"$EFFECTIVE_VERSION\"")
  fi
  if [[ "$DIST_FRESH" -eq 1 ]]; then
    TAURI_PATCH+=("\"build\":{\"beforeBuildCommand\":null}")
  fi
  if [[ "${#TAURI_PATCH[@]}" -gt 0 ]]; then
    PATCH_JSON="{$(IFS=,; echo "${TAURI_PATCH[*]}")}"
    (cd "$TAURI_DIR" && run cargo tauri build --no-bundle --config "$PATCH_JSON")
  else
    (cd "$TAURI_DIR" && run cargo tauri build --no-bundle)
  fi
else
  log "cargo-tauri not found; falling back to npm run build + cargo build --features tauri/custom-protocol"
  if [[ "$DIST_FRESH" -eq 0 ]]; then (cd "$REPO/frontend" && run npm run build); fi
  if [[ -n "$EFFECTIVE_VERSION" && "$EFFECTIVE_VERSION" != "$CONF_VERSION" ]]; then
    (cd "$REPO" && TAURI_CONFIG="{\"version\":\"$EFFECTIVE_VERSION\"}" run cargo build --release -p moss-desktop --features tauri/custom-protocol)
  else
    (cd "$REPO" && run cargo build --release -p moss-desktop --features tauri/custom-protocol)
  fi
fi

if [[ "$WITH_HOST" -eq 1 ]]; then
  if [[ "$SKIP_HOST_BUILD" -eq 1 && "$EFFECTIVE_VERSION" == "$CONF_VERSION" ]]; then
    if [[ "$DRY_RUN" -eq 0 && ! -s "$HOST_BIN" ]]; then
      echo "Prebuilt moss-host binary missing (--skip-host-build): $HOST_BIN" >&2
      exit 1
    fi
    log "Skipping moss-host build (--skip-host-build; reusing $HOST_BIN)"
  else
    if [[ "$SKIP_HOST_BUILD" -eq 1 ]]; then
      log "Release version ($EFFECTIVE_VERSION) differs from workspace ($CONF_VERSION); rebuilding moss-host despite --skip-host-build ..."
    else
      log "Building release moss-host ..."
    fi
    (cd "$REPO" && run cargo build --release -p moss-host)
  fi
fi

if [[ "$DRY_RUN" -eq 0 ]]; then
  [[ -s "$RELEASE_BIN" ]] || { echo "Release binary missing after build: $RELEASE_BIN" >&2; exit 1; }
  if [[ "$(stat -f %m "$RELEASE_BIN")" -lt $((STARTED_AT - 2)) ]]; then
    log "Note: Cargo reused the up-to-date release binary (no source changes detected)."
  fi
  log "Built release moss-desktop ($(du -h "$RELEASE_BIN" | awk '{print $1}'), sha256=$(sha256 "$RELEASE_BIN"))"
fi

RUNNING_DURING_PATCH=0
if [[ "$BUILD_ONLY" -eq 0 ]]; then
  if [[ -z "$APP" ]]; then
    log "No installed MOSS.app found in /Applications or ~/Applications; fresh binary is at target/release/moss-desktop."
    log "Install once from the DMG (see docs/developer/packaging-install.md section 3.9), then re-run to patch in place."
  else
    moss_running && RUNNING_DURING_PATCH=1
    MACOS_DIR="$APP/Contents/MacOS"
    CHANGED=0
    MAIN_REPLACED=0
    if replace_binary "$RELEASE_BIN" "$MACOS_DIR/moss-desktop"; then
      CHANGED=1
      MAIN_REPLACED=1
      log "Patched $MACOS_DIR/moss-desktop"
    else
      log "Installed moss-desktop already identical; skipped"
    fi
    if [[ -n "$HELPER_SOURCE" && "$HELPER_SOURCE" != "$MACOS_DIR/moss-voice-local" ]]; then
      if replace_binary "$HELPER_SOURCE" "$MACOS_DIR/moss-voice-local"; then
        CHANGED=1
        log "Patched voice helper (protocol $EXPECTED_PROTO) -> $MACOS_DIR/moss-voice-local"
      fi
    fi
    if [[ -n "$EFFECTIVE_VERSION" && -f "$APP/Contents/Info.plist" ]]; then
      CURRENT_SHORT="$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist" 2>/dev/null || true)"
      CURRENT_BUILD="$(plutil -extract CFBundleVersion raw "$APP/Contents/Info.plist" 2>/dev/null || true)"
      if [[ "$CURRENT_SHORT" != "$EFFECTIVE_VERSION" || "$CURRENT_BUILD" != "$EFFECTIVE_VERSION" ]]; then
        PLIST_TMP="$APP/Contents/Info.plist.new-$$"
        run cp "$APP/Contents/Info.plist" "$PLIST_TMP"
        run chmod 644 "$PLIST_TMP"
        run plutil -replace CFBundleShortVersionString -string "$EFFECTIVE_VERSION" "$PLIST_TMP"
        run plutil -replace CFBundleVersion -string "$EFFECTIVE_VERSION" "$PLIST_TMP"
        run mv -f "$PLIST_TMP" "$APP/Contents/Info.plist"
        CHANGED=1
        log "Updated Info.plist bundle version -> $EFFECTIVE_VERSION"
      fi
    fi
    # --no-bundle never regenerates Info.plist, so top-level keys added to src-tauri/Info.plist (usage
    # descriptions such as NSLocationUsageDescription) would never reach the installed app, and macOS
    # silently drops permission requests whose usage description is missing. Sync keys that differ.
    SRC_PLIST="$TAURI_DIR/Info.plist"
    if [[ -f "$SRC_PLIST" && -f "$APP/Contents/Info.plist" ]]; then
      PLIST_KEYS_STALE=()
      while IFS= read -r key; do
        [[ -n "$key" ]] || continue
        src_val="$(plutil -extract "$key" xml1 -o - "$SRC_PLIST" 2>/dev/null || true)"
        dst_val="$(plutil -extract "$key" xml1 -o - "$APP/Contents/Info.plist" 2>/dev/null || true)"
        if [[ "$src_val" != "$dst_val" ]]; then
          PLIST_KEYS_STALE+=("$key")
        fi
      done < <(/usr/libexec/PlistBuddy -c "Print" "$SRC_PLIST" | sed -nE 's/^    ([A-Za-z0-9_.-]+) = .*/\1/p')
      if [[ "${#PLIST_KEYS_STALE[@]}" -gt 0 ]]; then
        if [[ "$DRY_RUN" -eq 1 ]]; then
          log "DRY RUN: would sync Info.plist keys: ${PLIST_KEYS_STALE[*]}"
        else
          PLIST_SYNC="$APP/Contents/Info.plist.new-$$"
          cp "$APP/Contents/Info.plist" "$PLIST_SYNC"
          chmod 644 "$PLIST_SYNC"
          for key in "${PLIST_KEYS_STALE[@]}"; do
            /usr/libexec/PlistBuddy -c "Delete :$key" "$PLIST_SYNC" >/dev/null 2>&1 || true
          done
          # PlistBuddy splits its -c command on spaces: merge from a space-free temp copy
          PLIST_SRC_TMP="$(mktemp -t moss-info-plist)"
          cp "$SRC_PLIST" "$PLIST_SRC_TMP"
          /usr/libexec/PlistBuddy -c "Merge $PLIST_SRC_TMP" "$PLIST_SYNC" >/dev/null
          rm -f "$PLIST_SRC_TMP"
          plutil -lint "$PLIST_SYNC" >/dev/null
          mv -f "$PLIST_SYNC" "$APP/Contents/Info.plist"
          CHANGED=1
          log "Synced Info.plist keys from src-tauri/Info.plist: ${PLIST_KEYS_STALE[*]}"
        fi
      fi
    fi
    # Re-seal the bundle only when something was replaced (ad-hoc, same identity '-' as tauri.conf.json).
    # If moss-desktop itself matched SHA-256 (MAIN_REPLACED=0), swap it onto a fresh inode first so
    # codesign never mutates an active Mach-O vnode mapped by a running MOSS process (Apple Silicon SIGKILL).
    if [[ "$CHANGED" -eq 1 ]]; then
      if [[ "$MAIN_REPLACED" -eq 0 && -f "$MACOS_DIR/moss-desktop" ]]; then
        MAIN_TMP="$MACOS_DIR/moss-desktop.new-$$"
        run cp "$MACOS_DIR/moss-desktop" "$MAIN_TMP"
        run chmod 755 "$MAIN_TMP"
        run mv -f "$MAIN_TMP" "$MACOS_DIR/moss-desktop"
      fi
      run codesign --force --sign - --preserve-metadata=entitlements,requirements,flags "$APP"
    else
      RUNNING_DURING_PATCH=0
    fi
    if [[ "$DRY_RUN" -eq 0 ]]; then
      codesign --verify --deep --strict "$APP"
      log "Signature verified: $APP (sha256 moss-desktop=$(sha256 "$MACOS_DIR/moss-desktop"))"
    fi
  fi
fi

if [[ "$SKIP_SWEEP" -eq 0 && "$DRY_RUN" -eq 0 ]] && command -v cargo-sweep >/dev/null 2>&1; then
  (cd "$REPO" && cargo sweep --time 3 >/dev/null 2>&1 || true)
fi

if [[ "$RUNNING_DURING_PATCH" -eq 1 ]]; then
  log "MOSS is currently open (left untouched); quit MOSS (Cmd+Q) and reopen to use the patched build."
fi

if [[ "$LAUNCH" -eq 1 && "$DRY_RUN" -eq 0 ]]; then
  if moss_running; then
    echo "MOSS is running; quit it first (never force-killed, to preserve 0x18 emergency-stop order)." >&2
    exit 1
  fi
  if [[ -n "$APP" ]]; then open "$APP"; else open "$RELEASE_BIN"; fi
fi
