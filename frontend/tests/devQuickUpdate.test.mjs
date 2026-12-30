import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const readRepo = (rel) => readFileSync(new URL(`../../${rel}`, import.meta.url));
const readRepoText = (rel) => readRepo(rel).toString("utf8");

test("dev-desktop.ps1, quick-update-desktop.ps1, and clean-build-cache.ps1 stay pure ASCII and preserve I-7 shutdown safety", () => {
  for (const script of ["scripts/dev-desktop.ps1", "scripts/quick-update-desktop.ps1", "scripts/clean-build-cache.ps1"]) {
    const bytes = readRepo(script);
    const badIndex = bytes.findIndex((byte) => byte > 0x7f);
    assert.equal(badIndex, -1, `${script} contains non-ASCII byte at offset ${badIndex}`);
  }

  const quick = readRepoText("scripts/quick-update-desktop.ps1");
  assert.match(quick, /--no-bundle/);
  assert.match(quick, /Assert-MossNotRunning/);
  assert.match(quick, /Resolve-EffectiveMossVersion/);
  assert.match(quick, /MOSS_RELEASE_VERSION/);
  assert.doesNotMatch(quick, /Stop-Process[^\r\n]*(moss-desktop|moss-voice-local)/i, "must never force-kill running MOSS or voice helper");
  assert.doesNotMatch(quick, /taskkill[^\r\n]*(moss-desktop|moss-voice-local)/i, "must never force-kill running MOSS or voice helper");

  const tauriConf = JSON.parse(readRepoText("apps/desktop/src-tauri/tauri.conf.json"));
  const pkgJson = JSON.parse(readRepoText("frontend/package.json"));
  assert.equal(pkgJson.version, tauriConf.version, "frontend/package.json version must match tauri.conf.json");

  const rootCargo = readRepoText("Cargo.toml");
  const workspacePkgBlock = rootCargo.match(/\[workspace\.package\]([\s\S]*?)(?=\n\[|$)/);
  assert.ok(workspacePkgBlock, "root Cargo.toml must declare [workspace.package]");
  const versionPattern = new RegExp(`^version\\s*=\\s*"${tauriConf.version.replace(/\./g, "\\.")}"`, "m");
  assert.match(
    workspacePkgBlock[1],
    versionPattern,
    `root Cargo.toml [workspace.package] version must match tauri.conf.json (${tauriConf.version})`,
  );
  const memberMatches = [...rootCargo.matchAll(/"((?:apps|crates)\/[^"]+)"/g)].map((m) => m[1]);
  assert.ok(memberMatches.length >= 16, "workspace members must be parsable from root Cargo.toml");
  for (const dir of memberMatches) {
    const manifest = readRepoText(`${dir}/Cargo.toml`);
    const matchesExplicit = versionPattern.test(manifest);
    const inheritsWorkspace = /^version\.workspace\s*=\s*true$/m.test(manifest);
    assert.ok(
      matchesExplicit || inheritsWorkspace,
      `${dir}/Cargo.toml must declare version = "${tauriConf.version}" or version.workspace = true`,
    );
  }
  for (const standalone of ["apps/moss-voice-local", "crates/moss-voice-local-proto"]) {
    const manifest = readRepoText(`${standalone}/Cargo.toml`);
    assert.match(
      manifest,
      versionPattern,
      `${standalone}/Cargo.toml standalone version must match tauri.conf.json (${tauriConf.version})`,
    );
  }
});

test("quick-update, dev-desktop, and start.bat verify PROTOCOL_VERSION and sync moss-voice-local.exe next to moss-desktop.exe", () => {
  const protoSrc = readRepoText("crates/moss-voice-local-proto/src/lib.rs");
  const protoMatch = protoSrc.match(/pub\s+const\s+PROTOCOL_VERSION\s*:\s*u32\s*=\s*(\d+)\s*;/);
  assert.ok(protoMatch && Number(protoMatch[1]) >= 4, "PROTOCOL_VERSION must be parsable from moss-voice-local-proto");

  const quick = readRepoText("scripts/quick-update-desktop.ps1");
  assert.match(quick, /Get-ExpectedVoiceHelperProtocol/);
  assert.match(quick, /Get-BinaryVoiceHelperProtocol/);
  assert.match(quick, /target\/release\/moss-voice-local\.exe/);
  assert.match(quick, /Sync-HelperBinary\s+\$activeHelperSource\s+\$releaseHelperExe/);

  const dev = readRepoText("scripts/dev-desktop.ps1");
  assert.match(dev, /Ensure-DevVoiceHelper/);
  assert.match(dev, /Resolve-EffectiveMossVersion/);
  assert.match(dev, /MOSS_RELEASE_VERSION/);
  assert.match(dev, /TAURI_CONFIG/);
  assert.match(dev, /Test-MossViteHttp/);
  assert.match(dev, /Test-CommandLineMatchesFrontendDir/);
  assert.match(dev, /Test-MossViteProcess/);
  assert.match(dev, /Test-VerifiedMossViteOrigin/);
  assert.match(dev, /target\/debug\/moss-voice-local\.exe/);
  assert.doesNotMatch(dev, /Stop-Process[^\r\n]*(moss-desktop|moss-voice-local)/i);
  assert.doesNotMatch(dev, /taskkill[^\r\n]*(moss-desktop|moss-voice-local)/i);

  const startBat = readRepoText("scripts/start.bat");
  assert.match(startBat, /PROTOCOL_VERSION/);
  assert.match(startBat, /moss-voice-local\.exe/);
});

test("macOS quick-update-desktop.sh stays ASCII, patches MOSS.app atomically, re-signs, and never kills MOSS", () => {
  const bytes = readRepo("scripts/quick-update-desktop.sh");
  const badIndex = bytes.findIndex((byte) => byte > 0x7f);
  assert.equal(badIndex, -1, `quick-update-desktop.sh contains non-ASCII byte at offset ${badIndex}`);

  const quick = readRepoText("scripts/quick-update-desktop.sh");
  assert.match(quick, /--no-bundle/);
  assert.match(quick, /PROTOCOL_VERSION/);
  assert.match(quick, /binary_protocol/);
  // Atomic replace: write next to the target, sign, then rename over it (running MOSS keeps the old inode)
  assert.match(quick, /\.new-\$\$/);
  assert.match(quick, /mv -f "\$tmp" "\$dst"/);
  assert.match(quick, /codesign --verify --deep --strict/);
  assert.match(quick, /resolve_effective_version/);
  assert.match(quick, /MAIN_REPLACED=0/);
  assert.match(quick, /Info\.plist\.new-\$\$/);
  assert.match(quick, /plutil -replace CFBundleShortVersionString/);
  assert.match(quick, /MOSS_RELEASE_VERSION/);
  // Running detection must match the executable path (ps comm), not argv, exclude hidden agent supervisors, and must not use grep -q under pipefail
  assert.match(quick, /ps -axo comm=/);
  assert.match(quick, /--moss-agent-supervisor/);
  assert.doesNotMatch(quick, /moss_running\(\)[^\n]*grep -q/);
  assert.doesNotMatch(quick, /\b(pkill|killall)\b/, "must never force-kill running MOSS or voice helper");
  assert.doesNotMatch(quick, /\bkill\s+-?\d*\s*\$/, "must never force-kill running MOSS or voice helper");
});

test("Vite dev server pins 127.0.0.1:5177 with React Fast Refresh; voice-private entry removed (n67)", () => {
  const viteConfig = readRepoText("frontend/vite.config.mjs");
  assert.match(viteConfig, /@vitejs\/plugin-react/);
  assert.match(viteConfig, /host:\s*"127\.0\.0\.1"/);
  assert.match(viteConfig, /port:\s*5177/);
  assert.match(viteConfig, /strictPort:\s*true/);
  assert.doesNotMatch(viteConfig, /voice-private\.html/, "独立安全窗口已取消（2026-11-07 n67）");

  const tauriConf = JSON.parse(readRepoText("apps/desktop/src-tauri/tauri.conf.json"));
  assert.equal(Object.hasOwn(tauriConf.build ?? {}, "devUrl"), false, "packaged boot page stays on tauri.localhost; dev UI goes through MOSS_DEV_UI_ORIGIN");
});

test("MOSS_DEV_UI_ORIGIN is restricted to debug builds and loopback Vite ports only", () => {
  const libRs = readRepoText("apps/desktop/src-tauri/src/lib.rs");
  assert.match(libRs, /fn resolve_dev_ui_origin\(\)\s*->\s*Option<String>[\s\S]*?#\[cfg\(not\(debug_assertions\)\)\]\s*\{\s*None\s*\}/);
  assert.match(libRs, /"http:\/\/127\.0\.0\.1:5177"\s*\|\s*"http:\/\/127\.0\.0\.1:5173"/);
  assert.match(libRs, /is_trusted_main_with_dev/);
});

test("Magpie-style cloud parallel release workflow and slimmed sidecar script stay pure ASCII and enforce release gates", () => {
  for (const script of [
    "scripts/release-tag.ps1",
    "scripts/voice-helper/build-sidecar-installer.ps1",
    "scripts/voice-helper/audit-native-licenses.ps1",
  ]) {
    const bytes = readRepo(script);
    const badIndex = bytes.findIndex((byte) => byte > 0x7f);
    assert.equal(badIndex, -1, `${script} contains non-ASCII byte at offset ${badIndex}`);
  }

  const sidecar = readRepoText("scripts/voice-helper/build-sidecar-installer.ps1");
  assert.match(sidecar, /\[switch\]\$SkipFrontendBuild/);
  assert.match(sidecar, /\[switch\]\$IncludeFullNativeEvidence/);
  assert.match(sidecar, /\[string\]\$VersionOverride/);
  assert.match(sidecar, /\[string\]\$EmitGplSourceZip/);
  assert.match(sidecar, /\[switch\]\$AllowUnauditedInternal/);
  assert.match(sidecar, /beforeBuildCommand\s*=\s*''/);
  assert.match(sidecar, /audit-native-licenses\.ps1/);

  const releaseYml = readRepoText(".github/workflows/release.yml");
  const buildYml = readRepoText(".github/workflows/build-release.yml");
  assert.match(buildYml, /name:\s*release-frontend-dist/);
  for (const job of ["prepare:", "windows-lite:", "windows-offline-voice:", "macos-universal:", "android-apk:", "manifest:"]) {
    assert.ok(buildYml.includes(`\n  ${job}\n`), `build-release.yml must include job ${job}`);
  }
  for (const job of ["prepare:", "build:", "publish:"]) {
    assert.ok(releaseYml.includes(`\n  ${job}\n`), `release.yml must include job ${job}`);
  }
  assert.match(releaseYml, /sidecar_release_ready/);
  assert.match(releaseYml, /desktop_packages\["darwin-aarch64"\]/);
  assert.match(buildYml, /-Dorg\.gradle\.daemon=false/);
  assert.match(buildYml, /MOSS_RELEASE_VERSION:/);
  assert.match(buildYml, /MOSS_\$\{env:VERSION\}_windows_x64_portable\.exe/);
  assert.match(readRepoText("scripts/publish-release.mjs"), /MOSS_\$\{version\}_windows_x64_portable\.exe/);
  assert.doesNotMatch(releaseYml, /keytool -genkeypair/, "release.yml must require fixed Android signing keystore");

  const androidGradle = readRepoText("apps/desktop/src-tauri/gen/android/build.gradle.kts");
  assert.match(androidGradle, /^\s*buildscript\s*\{/, "buildscript {} must appear first in Gradle Kotlin DSL");
  assert.match(androidGradle, /System\.getenv\("CI"\)\s*!=\s*"true"\s*&&\s*System\.getenv\("GITHUB_ACTIONS"\)\s*!=\s*"true"/);

  const buildSrcGradle = readRepoText("apps/desktop/src-tauri/gen/android/buildSrc/build.gradle.kts");
  assert.match(buildSrcGradle, /System\.getenv\("CI"\)\s*!=\s*"true"\s*&&\s*System\.getenv\("GITHUB_ACTIONS"\)\s*!=\s*"true"/);
});
