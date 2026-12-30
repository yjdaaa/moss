#!/usr/bin/env bash
# 只在标签发布流程里运行：给已通过清单核验的产物签名。
# 用法：sign-release-assets.sh <产物目录> <版本> <sidecar_ready: true|false>
# Android 必须使用仓库固定证书，缺密钥、缺工具或证书不符都失败；
# 未配置 TAURI_SIGNING_PRIVATE_KEY 时不生成 .sig，发布流程据此不发应用内更新清单。
set -euo pipefail

DIST="$1"
VERSION="$2"
SIDECAR_READY="$3"
fail() { echo "::error::$1" >&2; exit 1; }

if [[ -z "${KEYSTORE_B64// }" || -z "${KEY_ALIAS// }" || -z "${KEY_PASSWORD// }" ]]; then
  fail "Android release requires fixed signing secrets: ANDROID_KEYSTORE_BASE64, ANDROID_KEY_ALIAS, and ANDROID_KEY_PASSWORD."
fi
# Build Tools 37 changed --print-certs to report signers by signature scheme.
TOOLS="$ANDROID_HOME/build-tools/$ANDROID_RELEASE_BUILD_TOOLS"
for tool in zipalign apksigner; do
  [[ -x "$TOOLS/$tool" ]] || fail "Android $tool is required for release signing."
done

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
KS_FILE="$WORK/release.jks"
(umask 077; printf '%s' "$KEYSTORE_B64" | tr -d '\r\n' | base64 --decode > "$KS_FILE")
[[ -s "$KS_FILE" ]] || fail "Decoded ANDROID_KEYSTORE_BASE64 file is empty."
CERT_FILE="$WORK/cert.der"
if ! keytool -exportcert -keystore "$KS_FILE" -alias "$KEY_ALIAS" -storepass:env KEY_PASSWORD -file "$CERT_FILE" >/dev/null 2>&1; then
  fail "Failed to validate ANDROID_KEYSTORE_BASE64 / ANDROID_KEY_ALIAS / ANDROID_KEY_PASSWORD with keytool."
fi
EXPECTED_SHA256="$(sha256sum "$CERT_FILE" | awk '{print $1}')"
[[ "$EXPECTED_SHA256" =~ ^[0-9a-f]{64}$ ]] || fail "Cannot derive Android release certificate SHA-256."

APK="$DIST/MOSS_${VERSION}_android_aarch64.apk"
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

if [[ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
  echo "::notice::TAURI_SIGNING_PRIVATE_KEY is not configured; in-app update signatures are skipped."
  exit 0
fi
UPDATES=("$DIST/MOSS_${VERSION}_x64-lite-setup.exe" "$APK")
if [[ "$SIDECAR_READY" == "true" ]]; then
  UPDATES+=("$DIST/MOSS_${VERSION}_x64-offline-voice-setup.exe" "$DIST/MOSS_${VERSION}_macos_universal.app.tar.gz")
fi
for file in "${UPDATES[@]}"; do
  cargo-tauri signer sign --app-version "$VERSION" "$file"
  test -s "$file.sig"
done
