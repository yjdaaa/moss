#!/usr/bin/env bash
# 只在标签发布流程里运行：给已通过清单核验的产物签名。两个子命令在不同步骤执行，各自只拿到自己的密钥。
#   sign-release-assets.sh android <产物目录> <版本>
#       用仓库固定证书对齐并签名 APK；缺密钥、缺工具或证书不符都失败。
#   sign-release-assets.sh updates <产物目录> <版本> <sidecar_ready: true|false> <updater-pubkey.txt>
#       生成应用内更新签名，并用该提交内置的公钥逐个验证；未配置私钥时不生成 .sig，发布流程据此不发更新清单。
set -euo pipefail

MODE="$1"
DIST="$2"
VERSION="$3"
APK="$DIST/MOSS_${VERSION}_android_aarch64.apk"
fail() { echo "::error::$1" >&2; exit 1; }
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

sign_android() {
  if [[ -z "${KEYSTORE_B64// }" || -z "${KEY_ALIAS// }" || -z "${KEY_PASSWORD// }" ]]; then
    fail "Android release requires fixed signing secrets: ANDROID_KEYSTORE_BASE64, ANDROID_KEY_ALIAS, and ANDROID_KEY_PASSWORD."
  fi
  # Build Tools 37 changed --print-certs to report signers by signature scheme.
  TOOLS="$ANDROID_HOME/build-tools/$ANDROID_RELEASE_BUILD_TOOLS"
  for tool in zipalign apksigner; do
    [[ -x "$TOOLS/$tool" ]] || fail "Android $tool is required for release signing."
  done

  KS_FILE="$WORK/release.jks"
  (umask 077; printf '%s' "$KEYSTORE_B64" | tr -d '\r\n' | base64 --decode > "$KS_FILE")
  [[ -s "$KS_FILE" ]] || fail "Decoded ANDROID_KEYSTORE_BASE64 file is empty."
  CERT_FILE="$WORK/cert.der"
  if ! keytool -exportcert -keystore "$KS_FILE" -alias "$KEY_ALIAS" -storepass:env KEY_PASSWORD -file "$CERT_FILE" >/dev/null 2>&1; then
    fail "Failed to validate ANDROID_KEYSTORE_BASE64 / ANDROID_KEY_ALIAS / ANDROID_KEY_PASSWORD with keytool."
  fi
  EXPECTED_SHA256="$(sha256sum "$CERT_FILE" | awk '{print $1}')"
  [[ "$EXPECTED_SHA256" =~ ^[0-9a-f]{64}$ ]] || fail "Cannot derive Android release certificate SHA-256."

  UNSIGNED="$DIST/MOSS_${VERSION}_android_aarch64-unsigned.apk"
  # 对齐必须在签名之前；16 KB 页对齐供新版 Android 直接映射 .so。
  # 签名方案与此前 Gradle 产出的正式包一致，只用 v2（minSdk 24 起都支持）。
  "$TOOLS/zipalign" -P 16 -f 4 "$UNSIGNED" "$WORK/aligned.apk"
  "$TOOLS/zipalign" -c -P 16 4 "$WORK/aligned.apk"
  "$TOOLS/apksigner" sign --ks "$KS_FILE" --ks-key-alias "$KEY_ALIAS" \
    --ks-pass env:KEY_PASSWORD --key-pass env:KEY_PASSWORD --v3-signing-enabled false --v4-signing-enabled false \
    --out "$WORK/signed.apk" "$WORK/aligned.apk"
  SIGNING_INFO="$("$TOOLS/apksigner" verify --print-certs "$WORK/signed.apk")"
  ACTUAL_SHA256="$(printf '%s\n' "$SIGNING_INFO" | awk -F': ' '/^Signer #[0-9]+ certificate SHA-256 digest: / {print tolower($2)}')"
  if [[ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]]; then
    printf 'Expected certificate SHA-256: %s\nAPK certificate SHA-256: %s\n' "$EXPECTED_SHA256" "${ACTUAL_SHA256:-<missing>}" >&2
    fail "APK signer does not match the configured Android release certificate."
  fi
  mv "$WORK/signed.apk" "$APK"
  rm "$UNSIGNED"
}

sign_updates() {
  if [[ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
    echo "::notice::TAURI_SIGNING_PRIVATE_KEY is not configured; in-app update signatures are skipped."
    return
  fi
  SIDECAR_READY="$1"
  UPDATES=("$DIST/MOSS_${VERSION}_x64-lite-setup.exe" "$APK")
  if [[ "$SIDECAR_READY" == "true" ]]; then
    UPDATES+=("$DIST/MOSS_${VERSION}_x64-offline-voice-setup.exe" "$DIST/MOSS_${VERSION}_macos_universal.app.tar.gz")
  fi
  # 与 app_update.rs 的 parse_pubkey 相同：取第一行非注释内容。公钥和 .sig 都是 minisign 文本再做一层 base64。
  awk '{gsub(/^[ \t\r]+|[ \t\r]+$/, "")} $0 != "" && !/^#/ {print; exit}' "$2" | base64 --decode > "$WORK/update.pub"
  [[ -s "$WORK/update.pub" ]] || fail "No update public key found in $2."
  for file in "${UPDATES[@]}"; do
    cargo-tauri signer sign --app-version "$VERSION" "$file"
    # 与 app_update.rs 的 verify_package_reader 相同：只认预哈希格式，trusted comment 必须绑定本版本。
    base64 --decode < "$file.sig" > "$WORK/update.minisig"
    COMMENT="$(minisign -V -H -Q -p "$WORK/update.pub" -x "$WORK/update.minisig" -m "$file")" ||
      fail "$(basename "$file"): signature does not verify with the update public key built into this commit."
    SIGNED_VERSION="$(printf '%s' "$COMMENT" | tr '\t' '\n' | sed -n 's/^version://p' | head -n 1)"
    [[ "$SIGNED_VERSION" == "$VERSION" ]] ||
      fail "$(basename "$file"): signature is bound to version '${SIGNED_VERSION:-<missing>}', expected '$VERSION'."
  done
}

case "$MODE" in
  android) sign_android ;;
  updates) sign_updates "$4" "$5" ;;
  *) fail "Unknown mode: $MODE" ;;
esac
