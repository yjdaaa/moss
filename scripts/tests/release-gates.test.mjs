// 发布门禁、Android 固定签名、macOS 手动标签校验与 CI 覆盖回归测试。
import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, lstatSync, mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { checkSidecarLicenseGate, EXPECTED_ORT_ROOT_SHA256, REQUIRED_NATIVE_LIBS } from "../voice-helper/check-sidecar-license-gate.mjs";
import { resolveSuiteFiles } from "../test_e2e.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const python = process.platform === "win32" ? "python" : "python3";
// WindowsApps 的 bash 可能是 WSL 启动器，使用当前 Git for Windows 自带的 Bash。
const bash = process.platform === "win32"
  ? resolve(execFileSync("git", ["--exec-path"], { encoding: "utf8" }).trim(), "../../../bin/bash.exe")
  : "bash";
const readRepo = (rel) => readFileSync(join(REPO_ROOT, rel), "utf8");

function sha256Hex(buf) {
  return createHash("sha256").update(buf).digest("hex").toLowerCase();
}

function extractBetweenMarkers(text, beginMarker, endMarker) {
  const start = text.indexOf(beginMarker);
  const end = text.indexOf(endMarker);
  assert.ok(start >= 0 && end > start, `Missing markers ${beginMarker}..${endMarker}`);
  return text.slice(start + beginMarker.length, end);
}

function stripYamlIndent(block) {
  const lines = block.replace(/\r\n/g, "\n").split("\n");
  const indents = lines.filter((l) => l.trim().length > 0).map((l) => l.match(/^ */)[0].length);
  const minIndent = indents.length > 0 ? Math.min(...indents) : 0;
  return lines.map((l) => l.slice(minIndent)).join("\n");
}

test("Android release verification accepts only the configured certificate", {
  skip: process.platform === "win32",
}, () => {
  const yaml = readRepo(".github/workflows/release.yml");
  assert.match(yaml, /keytool -exportcert -keystore/);
  assert.match(yaml, /MOSS_ANDROID_EXPECTED_CERT_SHA256=%s/);
  assert.match(yaml, /ANDROID_RELEASE_BUILD_TOOLS: '36\.0\.0'/);
  assert.match(yaml, /"\$SDKMGR" --install .*"build-tools;\$ANDROID_RELEASE_BUILD_TOOLS"/);
  assert.doesNotMatch(yaml, /keytool -printcert -jarfile/);
  const shell = stripYamlIndent(extractBetweenMarkers(
    yaml,
    '          test -s "$APK_SRC"\n',
    '          cp "$APK_SRC"',
  ));
  const root = mkdtempSync(join(tmpdir(), "moss-android-cert-"));
  try {
    const tools = join(root, "build-tools", "36.0.0");
    mkdirSync(tools, { recursive: true });
    writeFileSync(join(tools, "apksigner"), [
      "#!/usr/bin/env bash",
      '[[ "$1" == verify && "$2" == --print-certs && "$3" == synthetic.apk ]] || exit 2',
      'printf "%s\n" "$MOSS_FIXTURE_APK_CERTS"',
      'exit "$MOSS_FIXTURE_APKSIGNER_EXIT"',
      "",
    ].join("\n"), { mode: 0o755 });
    const expected = "a".repeat(64);
    const cert = (id, hash) => "Signer #" + id + " certificate SHA-256 digest: " + hash;
    const newerTools = join(root, "build-tools", "37.0.0");
    mkdirSync(newerTools, { recursive: true });
    writeFileSync(join(newerTools, "apksigner"), [
      "#!/usr/bin/env bash",
      'printf "V2 Signer: certificate SHA-256 digest: %s\\n" "$MOSS_ANDROID_EXPECTED_CERT_SHA256"',
      "",
    ].join("\n"), { mode: 0o755 });
    const verify = (certs, exitCode = "0", sdk = root) => spawnSync(
      "bash",
      ["-euo", "pipefail", "-c", shell],
      {
        cwd: root,
        encoding: "utf8",
        env: {
          PATH: process.env.PATH,
          ANDROID_HOME: sdk,
          ANDROID_RELEASE_BUILD_TOOLS: "36.0.0",
          APK_SRC: "synthetic.apk",
          MOSS_ANDROID_EXPECTED_CERT_SHA256: expected,
          MOSS_FIXTURE_APK_CERTS: certs,
          MOSS_FIXTURE_APKSIGNER_EXIT: exitCode,
        },
      },
    );
    const good = verify(cert(1, expected.toUpperCase()));
    assert.equal(good.status, 0, good.stderr);
    const wrongDigest = "b".repeat(64);
    const wrongSigner = verify(cert(1, wrongDigest));
    assert.ok(wrongSigner.stderr.includes(`Expected certificate SHA-256: ${expected}`));
    assert.ok(wrongSigner.stderr.includes(`APK certificate SHA-256: ${wrongDigest}`));
    const invalid = [
      wrongSigner,
      verify(""),
      verify(cert(1, expected) + "\n" + cert(2, expected)),
      verify(cert(1, expected), "1"),
      verify(cert(1, expected), "0", join(root, "missing-sdk")),
    ];
    for (const rejected of invalid) {
      assert.ok(rejected.status > 0, rejected.stderr);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

function createApprovedSidecarFixture(rootDir) {
  const helperDir = join(rootDir, "apps", "moss-voice-local");
  const nativeDir = join(helperDir, "native-license-evidence");
  const rustDir = join(helperDir, "rust-license-evidence");
  mkdirSync(nativeDir, { recursive: true });
  mkdirSync(rustDir, { recursive: true });

  const lockText = `[[package]]
name = "demo-crate"
version = "1.2.3"
checksum = "${sha256Hex(Buffer.from("crate-bytes"))}"
`;
  writeFileSync(join(helperDir, "Cargo.lock"), lockText, "utf8");
  writeFileSync(
    join(helperDir, "THIRD_PARTY_NOTICES.md"),
    REQUIRED_NATIVE_LIBS.map((name) => `- ${name}`).join("\n") + "\n",
    "utf8",
  );

  const srcBytes = Buffer.from("upstream-source-tar");
  const licBytes = Buffer.from("MIT License");
  writeFileSync(join(nativeDir, "src.tar.gz"), srcBytes);
  writeFileSync(join(nativeDir, "LICENSE.txt"), licBytes);

  writeFileSync(
    join(helperDir, "native-source-evidence.json"),
    JSON.stringify({
      archive_sha256: "56ffcf3c454c1f14f7bc9887286cc8143e7e542dc632804e1c447d5f8d534eaf",
      macos_archive_sha256: "1".repeat(64),
      platforms: ["windows", "macos"],
      review_status: "approved",
      reviewed_by: "license-reviewer",
      limitations: [],
      libraries: REQUIRED_NATIVE_LIBS.map((name) => ({
        name,
        source_file: "src.tar.gz",
        source_sha256: sha256Hex(srcBytes),
        license_file: "LICENSE.txt",
        license_sha256: sha256Hex(licBytes),
      })),
    }),
    "utf8",
  );

  const ortDir = join(nativeDir, "ort-dependencies");
  mkdirSync(ortDir);
  writeFileSync(join(ortDir, "LICENSE.txt"), licBytes);
  const sourceNames = ("abseil_cpp coremltools cudnn_frontend cutlass cxxopts date dawn directx_headers dlpack eigen " +
    "extensions flatbuffers fp16 fxdiv gitlink-emsdk gitlink-libprotobuf-mutator gitlink-onnx google_benchmark " +
    "googletest googlexnnpack json kleidiai kleidiai-qmx microsoft_gsl microsoft_wil mimalloc mp11 onnx " +
    "onnx_tensorrt protobuf psimd pthreadpool pybind11 pytorch_cpuinfo re2 safeint tensorboard vulkan_headers").split(" ");
  const binaries = [
    "protoc_linux_aarch64", "protoc_linux_x64", "protoc_linux_x86", "protoc_mac_universal", "protoc_win32", "protoc_win64",
  ];
  const dependencies = sourceNames.map((name) => {
    const archive = Buffer.from(`fixture source: ${name}`);
    writeFileSync(join(ortDir, `${name}.tar.gz`), archive);
    return {
      name, collection: "collected_candidate", source_file: `ort-dependencies/${name}.tar.gz`,
      source_sha256: sha256Hex(archive), upstream_sha1: createHash("sha1").update(archive).digest("hex"),
      license_files: [{ file: "ort-dependencies/LICENSE.txt", sha256: sha256Hex(licBytes) }],
    };
  }).concat(binaries.map((name) => ({ name, collection: "not_collected_binary" })));
  writeFileSync(join(nativeDir, "ort-dependency-evidence.json"), JSON.stringify({
    release_ready: true,
    review_status: "approved",
    reviewed_by: "license-reviewer",
    root_archive_sha256: EXPECTED_ORT_ROOT_SHA256,
    gitlink_resolution_error: null,
    uncollected_sources: [],
    limitations: [],
    dependencies,
  }), "utf8");

  const crateBytes = Buffer.from("crate-bytes");
  const crateLicBytes = Buffer.from("Apache-2.0");
  writeFileSync(join(rustDir, "demo-crate-1.2.3.crate"), crateBytes);
  writeFileSync(join(rustDir, "demo-crate-1.2.3-LICENSE.txt"), crateLicBytes);
  writeFileSync(
    join(helperDir, "rust-source-evidence.json"),
    JSON.stringify({
      review_status: "approved",
      cargo_lock_sha256: sha256Hex(Buffer.from(lockText)),
      registry_packages: 1,
      missing_license_texts: [],
      packages: [
        {
          name: "demo-crate",
          version: "1.2.3",
          review_status: "approved",
          source_file: "demo-crate-1.2.3.crate",
          source_sha256: sha256Hex(crateBytes),
          license_files: [
            {
              file: "demo-crate-1.2.3-LICENSE.txt",
              sha256: sha256Hex(crateLicBytes),
            },
          ],
        },
      ],
    }),
    "utf8",
  );
}

test("[#21] 真实仓库的 sidecar 原生许可门禁在未闭环前 fail-closed 拒绝分发", () => {
  for (const platform of ["all", "windows", "macos"]) {
    const res = checkSidecarLicenseGate({ root: REPO_ROOT, platform });
    assert.equal(res.ready, false, `platform=${platform} 必须拒绝未审核 sidecar`);
    assert.ok(res.blockers.includes("native_source_correspondence_review_pending"));
    assert.ok(res.blockers.includes("transitive_source_license_closure_incomplete"));
    assert.ok(res.blockers.includes("rust_source_review_pending"));
  }

  const cli = spawnSync(
    process.execPath,
    ["scripts/voice-helper/check-sidecar-license-gate.mjs", "--platform", "all", "--require-complete"],
    { cwd: REPO_ROOT, encoding: "utf8" },
  );
  assert.notEqual(cli.status, 0, "--require-complete 必须返回非零退出码");
  assert.match(cli.stdout, /NV18_SIDECAR_RELEASE_READY=false/);
});

test("[#21] check-sidecar-license-gate.mjs 对完整审批与各类失败路径判定准确", () => {
  const tmp = mkdtempSync(join(tmpdir(), "moss-license-gate-"));
  try {
    createApprovedSidecarFixture(tmp);
    const ok = checkSidecarLicenseGate({ root: tmp, platform: "macos" });
    assert.deepEqual(ok, { ready: true, platform: "macos", blockers: [] });

    // Windows 平台必须同时核对固定预编译 archive
    const winMissing = checkSidecarLicenseGate({ root: tmp, platform: "windows" });
    assert.equal(winMissing.ready, false);
    assert.ok(winMissing.blockers.includes("pinned_archive_missing"));

    // 1. 存在未闭环 limitations 必须拒绝
    const evPath = join(tmp, "apps", "moss-voice-local", "native-source-evidence.json");
    const ev = JSON.parse(readFileSync(evPath, "utf8"));
    writeFileSync(evPath, JSON.stringify({ ...ev, limitations: ["open"] }), "utf8");
    assert.ok(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.includes("transitive_source_license_closure_incomplete"));

    // 2. 缺失 macOS provenance 必须拒绝
    writeFileSync(evPath, JSON.stringify({ ...ev, platforms: ["windows"] }), "utf8");
    assert.ok(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.includes("macos_native_license_provenance_unreviewed"));

    // 3. ORT 候选未审批清单不得自批
    writeFileSync(evPath, JSON.stringify(ev), "utf8");
    const ortPath = join(tmp, "apps", "moss-voice-local", "native-license-evidence", "ort-dependency-evidence.json");
    const approved = JSON.parse(readFileSync(ortPath, "utf8"));
    writeFileSync(ortPath, JSON.stringify({ ...approved, release_ready: false, review_status: "pending" }), "utf8");
    const pending = checkSidecarLicenseGate({ root: tmp, platform: "macos" });
    assert.equal(pending.ready, false);
    assert.deepEqual(pending.blockers, ["ort_candidate_receipt_unapproved"]);
    writeFileSync(ortPath, JSON.stringify(approved), "utf8");
    assert.equal(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).ready, true);
    writeFileSync(ortPath, JSON.stringify({ ...approved, dependencies: approved.dependencies.slice(1) }), "utf8");
    assert.ok(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.includes("ort_candidate_collection_incomplete"));
    const [first, ...rest] = approved.dependencies;
    writeFileSync(ortPath, JSON.stringify({ ...approved, dependencies: [{ ...first, name: "fake" }, ...rest] }), "utf8");
    assert.ok(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.includes("ort_dependency_set_mismatch"));
    writeFileSync(ortPath, JSON.stringify(approved), "utf8");
    const ortLicense = join(tmp, "apps", "moss-voice-local", "native-license-evidence", "ort-dependencies", "LICENSE.txt");
    writeFileSync(ortLicense, "证据字节被改动");
    assert.ok(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.includes("ort_evidence_bytes_changed"));

    // 4. 证据文件改为软链必须拒绝
    const licPath = join(tmp, "apps", "moss-voice-local", "native-license-evidence", "LICENSE.txt");
    rmSync(licPath);
    try {
      symlinkSync(join(dirname(licPath), "src.tar.gz"), licPath);
    } catch (error) {
      if (process.platform !== "win32" || error.code !== "EPERM") throw error;
      // 普通 Windows 账户可能无权创建文件软链，改在同一证据路径放置真实的目录联接。
      const outside = join(tmp, "outside");
      mkdirSync(outside);
      symlinkSync(outside, licPath, "junction");
    }
    assert.ok(lstatSync(licPath).isSymbolicLink());
    assert.ok(
      checkSidecarLicenseGate({ root: tmp, platform: "macos" }).blockers.some((b) =>
        b.startsWith("native_source_evidence_file_missing:") && b.endsWith(":license"),
      ),
    );
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

test("ORT 许可门禁拒绝同一份源码归档改名复制", (t) => {
  const tmp = mkdtempSync(join(tmpdir(), "moss-ort-duplicate-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  createApprovedSidecarFixture(tmp);
  assert.equal(checkSidecarLicenseGate({ root: tmp, platform: "macos" }).ready, true);

  const nativeDir = join(tmp, "apps", "moss-voice-local", "native-license-evidence");
  const receiptPath = join(nativeDir, "ort-dependency-evidence.json");
  const receipt = JSON.parse(readFileSync(receiptPath, "utf8"));
  const [original, duplicate] = receipt.dependencies;
  const renamed = "ort-dependencies/renamed.tar.gz";
  copyFileSync(join(nativeDir, original.source_file), join(nativeDir, renamed));
  Object.assign(duplicate, {
    source_file: renamed,
    source_sha256: original.source_sha256,
    upstream_sha1: original.upstream_sha1,
  });
  writeFileSync(receiptPath, JSON.stringify(receipt));

  assert.deepEqual(checkSidecarLicenseGate({ root: tmp, platform: "macos" }), {
    ready: false,
    platform: "macos",
    blockers: ["ort_source_archive_duplicate"],
  });
});

test("[#21] release.yml 的 latest.json 生成逻辑按真实构建产物发布并拦截未授权 sidecar 文件", () => {
  const releaseYml = readRepo(".github/workflows/release.yml");
  const rawBlock = extractBetweenMarkers(releaseYml, "# BEGIN LATEST_JSON_GENERATOR", "# END LATEST_JSON_GENERATOR");
  const dedented = stripYamlIndent(rawBlock);
  const pyMatch = dedented.match(/python3 - "\$VERSION" "\$TAG" "\$GITHUB_REPOSITORY" "\$SIDECAR_READY" <<'PY'\n([\s\S]*?)\nPY/);
  assert.ok(pyMatch, "应能提取 release.yml 的 latest.json Python 脚本");
  const pyCode = pyMatch[1];

  const runGenerator = (distFiles, { ver = "0.4.0", tag = "v0.4.0", repo = "yjdaaa/moss", sidecarReady = "false" } = {}) => {
    const work = mkdtempSync(join(tmpdir(), "moss-manifest-"));
    try {
      const dist = join(work, "dist");
      mkdirSync(dist, { recursive: true });
      for (const [name, content] of Object.entries(distFiles)) {
        writeFileSync(join(dist, name), content);
      }
      const res = spawnSync(python, ["-X", "utf8", "-", ver, tag, repo, sidecarReady], {
        cwd: work,
        input: pyCode,
        encoding: "utf8",
      });
      const latestPath = join(dist, "latest.json");
      const latest = res.status === 0 && readFileSyncSafe(latestPath);
      return { status: res.status, stdout: res.stdout, stderr: res.stderr, latest, remainingFiles: readdirSync(dist) };
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  };

  function readFileSyncSafe(p) {
    try {
      return JSON.parse(readFileSync(p, "utf8"));
    } catch {
      return null;
    }
  }

  // Case A: 普通包发布（sidecar_ready=false）：只生成 windows-x86_64-lite 与 android-aarch64，不生成 darwin-* 与 offline-voice
  const ordinary = runGenerator(
    {
      "MOSS_0.4.0_x64-lite-setup.exe": "lite",
      "MOSS_0.4.0_x64-lite-setup.exe.sig": "sig-lite",
      "MOSS_0.4.0_windows_x64_portable.exe": "portable",
      "MOSS_0.4.0_macos_universal.dmg": "dmg",
      "MOSS_0.4.0_android_aarch64.apk": "apk",
      "MOSS_0.4.0_android_aarch64.apk.sig": "sig-apk",
    },
    { sidecarReady: "false" },
  );
  assert.equal(ordinary.status, 0, ordinary.stderr);
  assert.deepEqual(Object.keys(ordinary.latest.platforms).sort(), [
    "android-aarch64",
    "windows-x86_64-lite",
  ]);
  assert.equal("darwin-aarch64" in ordinary.latest.platforms, false);
  assert.equal("darwin-x86_64" in ordinary.latest.platforms, false);
  assert.equal("windows-x86_64-offline-voice" in ordinary.latest.platforms, false);
  assert.equal(ordinary.remainingFiles.some((f) => f.endsWith(".sig")), false, ".sig 不得保留进发布目录");

  // Case B1: sidecar_ready=false 时混入 offline-voice 或 gpl-source 必须 fail-closed
  const leaked = runGenerator(
    {
      "MOSS_0.4.0_x64-lite-setup.exe": "lite",
      "MOSS_0.4.0_x64-offline-voice-setup.exe": "leaked-sidecar",
    },
    { sidecarReady: "false" },
  );
  assert.notEqual(leaked.status, 0, "未过门禁混入 sidecar 文件必须失败");

  // Case B2: sidecar_ready=false 时混入 macOS .app.tar.gz 更新包必须 fail-closed（防覆盖旧版带 helper 的 .app）
  const leakedDarwinUpdater = runGenerator(
    {
      "MOSS_0.4.0_x64-lite-setup.exe": "lite",
      "MOSS_0.4.0_x64-lite-setup.exe.sig": "sig-lite",
      "MOSS_0.4.0_macos_universal.dmg": "dmg",
      "MOSS_0.4.0_macos_universal.app.tar.gz": "tar",
      "MOSS_0.4.0_macos_universal.app.tar.gz.sig": "sig-mac",
      "MOSS_0.4.0_android_aarch64.apk": "apk",
      "MOSS_0.4.0_android_aarch64.apk.sig": "sig-apk",
    },
    { sidecarReady: "false" },
  );
  assert.notEqual(leakedDarwinUpdater.status, 0, "未过门禁不得产出或发布 darwin 应用内更新包");

  // Case C: sidecar_ready=true 时恢复 windows-x86_64-offline-voice 与 darwin-aarch64 / darwin-x86_64
  const full = runGenerator(
    {
      "MOSS_0.4.0_x64-lite-setup.exe": "lite",
      "MOSS_0.4.0_x64-lite-setup.exe.sig": "sig-lite",
      "MOSS_0.4.0_x64-offline-voice-setup.exe": "voice",
      "MOSS_0.4.0_x64-offline-voice-setup.exe.sig": "sig-voice",
      "moss-voice-local-0.4.0-gpl-source.zip": "src",
      "MOSS_0.4.0_macos_universal.app.tar.gz": "tar",
      "MOSS_0.4.0_macos_universal.app.tar.gz.sig": "sig-mac",
      "MOSS_0.4.0_android_aarch64.apk": "apk",
      "MOSS_0.4.0_android_aarch64.apk.sig": "sig-apk",
    },
    { sidecarReady: "true" },
  );
  assert.equal(full.status, 0, full.stderr);
  assert.deepEqual(Object.keys(full.latest.platforms).sort(), [
    "android-aarch64",
    "darwin-aarch64",
    "darwin-x86_64",
    "windows-x86_64-lite",
    "windows-x86_64-offline-voice",
  ]);

  // Case D: 无签名私钥时跳过 latest.json（未过门禁与过门禁均清理或跳过）
  const unsigned = runGenerator({
    "MOSS_0.4.0_x64-lite-setup.exe": "lite",
    "MOSS_0.4.0_macos_universal.dmg": "dmg",
    "MOSS_0.4.0_android_aarch64.apk": "apk",
  });
  assert.equal(unsigned.status, 0, unsigned.stderr);
  assert.equal(unsigned.latest, null);

  // Case E: 只有部分签名必须 fail-closed
  const partialSig = runGenerator({
    "MOSS_0.4.0_x64-lite-setup.exe": "lite",
    "MOSS_0.4.0_x64-lite-setup.exe.sig": "sig-lite",
    "MOSS_0.4.0_macos_universal.dmg": "dmg",
    "MOSS_0.4.0_android_aarch64.apk": "apk",
  });
  assert.notEqual(partialSig.status, 0, "部分缺失更新签名必须失败");
});

test("[#21/#22] 打包脚本、许可审计与 Android 正式签名门禁全部 fail-closed", () => {
  const auditPs1 = readRepo("scripts/voice-helper/audit-native-licenses.ps1");
  assert.match(auditPs1, /rust\.review_status -ne 'approved'/);
  assert.match(auditPs1, /ort\.release_ready -ne \$true -or \$ort\.review_status -ne 'approved'/);
  // native-source-evidence.json 核查必须在 $extracted 缺失分支外无条件执行
  const extractedCloseIdx = auditPs1.indexOf("NV18_ARCHIVE_HAS_NO_EMBEDDED_LICENSES_SIDECAR_EVIDENCE_REQUIRED=True");
  const evidenceCheckIdx = auditPs1.indexOf("NV18_REVIEWED_NATIVE_SOURCE_EVIDENCE_PRESENT=");
  const extractedElseIdx = auditPs1.indexOf("if (-not (Test-Path -LiteralPath $extracted");
  assert.ok(extractedElseIdx >= 0 && extractedCloseIdx > extractedElseIdx && evidenceCheckIdx > extractedCloseIdx);

  const sidecarPs1 = readRepo("scripts/voice-helper/build-sidecar-installer.ps1");
  assert.match(sidecarPs1, /\[switch\]\$AllowUnauditedInternal/);
  assert.match(sidecarPs1, /audit-native-licenses\.ps1/);
  assert.match(sidecarPs1, /-RequireComplete/);
  assert.ok(sidecarPs1.indexOf("& cargo build --release") < sidecarPs1.indexOf("& $auditScript -RequireComplete"));
  assert.ok(sidecarPs1.indexOf("& $auditScript -RequireComplete") < sidecarPs1.indexOf("Compress-Archive"));
  assert.match(sidecarPs1, /Refusing -EmitGplSourceZip with -AllowUnauditedInternal/);

  const macosSh = readRepo("scripts/build-macos-installer.sh");
  assert.match(macosSh, /^WITH_SIDECAR=0$/m, "macOS 打包脚本默认构建不含 sidecar 的普通包");
  assert.doesNotMatch(macosSh, /audit-native-licenses\.ps1/);
  assert.match(macosSh, /check-sidecar-license-gate\.mjs"? --platform macos --require-complete/);
  assert.match(macosSh, /Unexpected unaudited voice sidecar found/);
  const bashSyntax = spawnSync(bash, ["-n", "scripts/build-macos-installer.sh"], { cwd: REPO_ROOT, encoding: "utf8" });
  assert.equal(bashSyntax.status, 0, bashSyntax.stderr);

  const releaseYml = readRepo(".github/workflows/release.yml");
  assert.doesNotMatch(releaseYml, /keytool -genkeypair/, "正式发布绝不允许临时生成 Android 签名证书");
  assert.doesNotMatch(releaseYml, /ANDROID_FIXED_SIGNING=false/);
  assert.match(releaseYml, /ANDROID_KEYSTORE_BASE64.*ANDROID_KEY_ALIAS.*ANDROID_KEY_PASSWORD/);
  assert.match(releaseYml, /keytool -list -keystore/);
  assert.match(releaseYml, /MOSS_REQUIRE_ANDROID_RELEASE_SIGNING=true/);
  assert.match(releaseYml, /\$APKSIGNER"?\s+verify/);
  assert.match(releaseYml, /if:\s*needs\.prepare\.outputs\.sidecar_release_ready == 'true'/);
  assert.match(releaseYml, /不含离线语音/);
  assert.doesNotMatch(releaseYml, /audit-native-licenses\.ps1|--platform all/);
  assert.match(releaseYml, /id: license_gate[\s\S]*?--platform macos --require-complete/);
  assert.match(releaseYml, /TAURI_SIGNING_PRIVATE_KEY="" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""\s*\\\s*\n\s*bash scripts\/build-macos-installer\.sh --without-voice-sidecar/);
  assert.match(releaseYml, /if \[\[ "\$SIDECAR_READY" == "true" && -n "\$TAURI_SIGNING_PRIVATE_KEY" \]\]/);
  assert.match(releaseYml, /if \[\[ "\$SIDECAR_READY" == "true" && -f "dist\/MOSS_\$\{VERSION\}_macos_universal\.app\.tar\.gz" \]\]/);

  const androidAppGradle = readRepo("apps/desktop/src-tauri/gen/android/app/build.gradle.kts");
  assert.match(androidAppGradle, /MOSS_REQUIRE_ANDROID_RELEASE_SIGNING/);
  assert.match(androidAppGradle, /"keyAlias", "password", "storeFile"/);
});

test("[#25] CI 覆盖 Windows UI E2E、helper 编译测试与 Android 无上传 release 烟测", () => {
  assert.deepEqual(resolveSuiteFiles([]), [
    "frontend/tests/e2e/api.test.mjs",
    "frontend/tests/e2e/workbench.ui.test.mjs",
  ]);
  assert.deepEqual(resolveSuiteFiles(["--api-only"]), ["frontend/tests/e2e/api.test.mjs"]);
  assert.deepEqual(resolveSuiteFiles([], { MOSS_E2E_API_ONLY: "1" }), ["frontend/tests/e2e/api.test.mjs"]);

  const ciYml = readRepo(".github/workflows/ci.yml");
  assert.doesNotMatch(ciYml, /--api-only/, "CI Windows E2E 不得跳过 UI E2E");
  assert.match(ciYml, /node scripts\/test_e2e\.mjs/);
  assert.match(ciYml, /working-directory:\s*frontend[\s\S]*npm ci/);
  assert.match(ciYml, /working-directory:\s*apps\/moss-voice-local[\s\S]*cargo clippy --all-targets -- -D warnings/);
  assert.match(ciYml, /working-directory:\s*apps\/moss-voice-local[\s\S]*cargo test/);
  assert.match(ciYml, /working-directory:\s*apps\/moss-voice-local[\s\S]*cargo build --release/);
  assert.doesNotMatch(ciYml, /moss-voice-local\.exe/, "Windows CI 工件不得上传未经许可闭环的 helper");

  assert.match(ciYml, /path:\s*apps\/desktop\/src-tauri\/gen\/android\/app\/build\/outputs\/apk\/universal\/debug\/\*\.apk/);
  assert.match(ciYml, /cargo tauri android build --target aarch64 --apk --ci/);
  assert.match(ciYml, /app-universal-release-unsigned\.apk/);

  // CI 与 Release 加速及缓存防锁死契约
  const releaseYml = readRepo(".github/workflows/release.yml");
  const nextestToml = readRepo(".config/nextest.toml");
  assert.doesNotMatch(ciYml, /cache-on-failure:\s*true/, "CI 不得在失败时冻结残缺的不可变 rust-cache");
  assert.match(ciYml, /cancel-in-progress:\s*\$\{\{\s*github\.event_name == 'pull_request'\s*\}\}/, "main 推送不得中途取消避免路径分流漏测");
  assert.match(ciYml, /node scripts\/ci-changes\.mjs/);
  assert.match(ciYml, /MOSS_BROWSER_SHARD:\s*"\$\{\{\s*matrix\.shard\s*\}\}\/8"/);
  assert.match(ciYml, /cargo build --release -p moss-host -p moss-desktop --features moss-desktop\/custom-protocol/);
  assert.match(ciYml, /Add-MpPreference -ExclusionPath/);
  assert.match(ciYml, /CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER:\s*rust-lld\.exe/);
  assert.doesNotMatch(ciYml, /sccache-action|SCCACHE_GHA_ENABLED/, "禁止启用 GHA sccache 避免碎片挤爆 10 GB 缓存配额");
  assert.match(ciYml, /shared-key:\s*windows-release/);
  assert.match(ciYml, /shared-key:\s*android-aarch64/);

  assert.doesNotMatch(releaseYml, /sccache-action|SCCACHE_GHA_ENABLED/, "禁止启用 GHA sccache 避免碎片挤爆 10 GB 缓存配额");
  assert.match(releaseYml, /shared-key:\s*windows-release/);
  assert.match(releaseYml, /shared-key:\s*windows-offline-voice/);
  assert.match(releaseYml, /shared-key:\s*android-aarch64/);
  assert.match(releaseYml, /Cache Gradle wrapper and dependencies/);
  assert.match(releaseYml, /target:\s*\[aarch64-apple-darwin,\s*x86_64-apple-darwin\]/);
  assert.match(releaseYml, /MOSS_MACOS_PREBUILT_UNIVERSAL:\s*'1'/);
  assert.match(releaseYml, /lipo -create/);
  assert.match(nextestToml, /threads-required\s*=\s*"num-test-threads"/);
});

test("浏览器镜像与锁文件一致，分片不再现场下载系统依赖", () => {
  const ci = readRepo(".github/workflows/ci.yml");
  const browser = extractBetweenMarkers(ci, "  frontend-browser:", "  macos-workspace:");
  const version = JSON.parse(readRepo("frontend/package-lock.json")).packages["node_modules/playwright"].version;
  assert.ok(browser.includes(`image: mcr.microsoft.com/playwright:v${version}-resolute`));
  assert.doesNotMatch(browser, /playwright install|playwright-cache|\.cache\/ms-playwright/);
  assert.match(browser, /npm ci[\s\S]*npm run test:browser/);
});

test("Android 两种构建并行，只有 Debug 上传，发布只读相同的 Gradle 缓存", () => {
  const android = readRepo(".github/workflows/ci.yml").split("  android-build:\n")[1];
  assert.match(android, /fail-fast: false\s+matrix:\s+variant: \[release, debug\]/);
  assert.match(android, /Build Android Debug APK\s+if: matrix.variant == 'debug'\s+run:[\s\S]*android build --debug/);
  assert.match(android, /Upload Android Debug APK\s+if: matrix.variant == 'debug'/);
  assert.match(android, /Android Release Smoke Build \(No Upload\)\s+if: matrix.variant == 'release'[\s\S]*keystore\.properties[\s\S]*test -s "\$UNSIGNED_APK"/);
  assert.equal(android.match(/uses: actions\/upload-artifact/g).length, 1);
  assert.match(android, /rust-cache@v2\s+if: matrix.variant == 'release'\s+with:\s+prefix-key: v1-rust\s+shared-key: android-aarch64\n/);
  const gradleKey = android.match(/key: gradle-.+/)[0];
  assert.doesNotMatch(gradleKey, /Cargo\.lock/);
  assert.match(gradleKey, /gradle-wrapper\.properties.*gradle\.properties/);
  assert.ok(readRepo(".github/workflows/release.yml").includes(gradleKey));
});

test("CI 完整分片，前端检查与生产构建并行，标签发布只读 Rust 和 Gradle 缓存", () => {
  const ci = readRepo(".github/workflows/ci.yml");
  assert.ok(ci.includes("group: ci-${{ github.workflow }}-${{ github.event_name }}-${{ github.ref }}-${{ github.event_name == 'push' && github.run_id || 'latest' }}"));
  const build = extractBetweenMarkers(ci, "  frontend-build:", "  frontend-checks:");
  const checks = extractBetweenMarkers(ci, "  frontend-checks:", "  frontend-browser:");
  assert.match(build, /npm run build[\s\S]*name: frontend-dist/);
  assert.doesNotMatch(build, /npm run lint|node --test/);
  assert.match(checks, /npm run lint[\s\S]*tests\/\*\.test\.mjs[\s\S]*scripts\/tests\/\*\.test\.mjs/);
  assert.doesNotMatch(checks, /needs:|continue-on-error:/);
  assert.ok(checks.includes("suite: [scripts, '1/2', '2/2']"));
  assert.match(checks, /fail-fast: false/);
  assert.equal(checks.split("if: matrix.suite == 'scripts'").length - 1, 2);
  assert.ok(checks.includes("SUITE: ${{ matrix.suite }}"));
  assert.ok(checks.includes('if [[ "$SUITE" != scripts ]]; then'));
  assert.ok(checks.includes('node --test --test-shard="$SUITE" "${report[@]}" tests/*.test.mjs'));
  assert.match(checks, /else\s+node --test .*\.\.\/scripts\/tests\/\*\.test\.mjs/);
  for (const [platform, count] of [["macos", 3], ["windows", 2]]) {
    const call = ci.split(`  ${platform}-workspace:\n`)[1].split("\n\n")[0];
    assert.ok(call.includes(`needs: [changes, frontend-build, ${platform}-archive]`), "分片要等真实前端产物和测试归档");
    const archive = ci.split(`  ${platform}-archive:\n`)[1].split("\n\n")[0];
    assert.match(archive, /needs: changes\n[\s\S]*uses: \.\/\.github\/workflows\/rust-archive\.yml/);
    assert.ok(archive.includes("platform: " + platform));
    assert.match(call, /uses: \.\/\.github\/workflows\/rust-tests\.yml/);
    assert.ok(call.includes("platform: " + platform));
    const shards = JSON.parse(call.match(/shards: '(\[.*\])'/)[1]);
    assert.deepEqual(shards, Array.from({ length: count }, (_, i) => i + 1));
  }
  assert.equal(ci.match(/cargo test --doc --workspace/g)?.length, 2);
  assert.doesNotMatch(ci, /cargo nextest run/);
  const release = readRepo(".github/workflows/release.yml");
  for (const workflow of [ci, release]) {
    assert.match(workflow, /fetch-depth: 0\s+filter: blob:none/);
  }
  assert.equal(release.split("save-if: ${{ github.ref_type != 'tag' }}").length - 1, 4);
  assert.match(release, /Cache Gradle wrapper and dependencies\s+uses: actions\/cache\/restore@v4/);
});

test("每个平台只归档一次，分片从同轮工件运行，增量数据与依赖及正式发布隔离", () => {
  const ci = readRepo(".github/workflows/ci.yml");
  const workflow = readRepo(".github/workflows/rust-tests.yml");
  const archive = readRepo(".github/workflows/rust-archive.yml").split("  archive:")[1];
  const testJob = workflow.split("  test:")[1];
  assert.doesNotMatch(archive, /matrix:|moss-voice-local\.exe/);
  assert.match(archive, /cargo nextest archive --workspace --archive-file tests\.tar\.zst/);
  assert.match(archive, /upload-artifact@v4[\s\S]*path: tests\.tar\.zst[\s\S]*if-no-files-found: error/);
  for (const job of [archive, testJob]) {
    assert.ok(job.includes("name: nextest-${{ inputs.platform }}"));
    assert.ok(job.includes("runs-on: ${{ inputs.platform }}-latest"));
  }
  assert.match(testJob, /name: frontend-dist/);
  assert.match(testJob, /fail-fast: false/);
  assert.match(archive, /mkdir -p frontend\/dist/);
  assert.doesNotMatch(archive, /download-artifact/);
  assert.ok(testJob.includes("shard: ${{ fromJSON(inputs.shards) }}"));
  assert.ok(testJob.includes("nextest,tauri-cli"));
  assert.ok(testJob.includes('--extract-to "${{ github.workspace }}"'), "保留 macOS 看守测试的 CARGO_BIN_EXE 路径");
  assert.doesNotMatch(testJob, /--extract-overwrite/);
  assert.match(testJob, /cargo nextest run\s+--archive-file [^\n]*tests\.tar\.zst/);
  assert.ok(testJob.includes("--partition slice:${{ matrix.shard }}/${{ strategy.job-total }}"));
  assert.ok(testJob.includes("--no-fail-fast"));
  assert.doesNotMatch(testJob, /cargo (build|test|nextest archive)|rust-cache|continue-on-error/);

  const win = extractBetweenMarkers(ci, "  windows-release-e2e:", "  android-build:");
  for (const [block, profile] of [[archive, "debug"], [win, "release"]]) {
    assert.ok(block.includes(`path: target/${profile}/incremental`));
    const prefix = "inc-v1-${{ runner.os }}-${{ runner.arch }}-" + profile +
      "-${{ steps.toolchain.outputs.cachekey }}-${{ hashFiles('Cargo.lock') }}-";
    const manifests = "${{ hashFiles('Cargo.toml', 'crates/**/Cargo.toml', 'apps/**/Cargo.toml') }}";
    assert.ok(block.includes("key: " + prefix + manifests + "\n"), "源码和前端产物变化不应重复写入整份增量缓存");
    assert.ok(block.includes("restore-keys: |\n            " + prefix));
    assert.match(block, /CARGO_INCREMENTAL: .*refs\/heads\/main.*&& '1' \|\| '0'/);
  }
  assert.doesNotMatch(readRepo(".github/workflows/release.yml"), /inc-v1-|tests\.tar\.zst/);
});

test("[#26/#21] release-macos.yml 先解析绑定目标标签与版本再 checkout，且默认禁用未闭环 sidecar", () => {
  const macYml = readRepo(".github/workflows/release-macos.yml");
  const metaPos = macYml.indexOf("id: meta");
  const checkoutPos = macYml.indexOf("uses: actions/checkout@v4");
  const buildPos = macYml.indexOf("Build Universal macOS .app & .dmg");
  const attachPos = macYml.indexOf("Attach macOS DMG to GitHub Release");
  assert.ok(metaPos > 0 && checkoutPos > metaPos && buildPos > checkoutPos && attachPos > buildPos);
  assert.match(macYml, /ref:\s*\$\{\{\s*steps\.meta\.outputs\.checkout_ref\s*\}\}/);
  assert.match(macYml, /include_voice_sidecar:[\s\S]*default:\s*false/);
  assert.match(macYml, /CFBundleShortVersionString/);
  assert.doesNotMatch(macYml, /audit-native-licenses\.ps1|--platform all/);
  assert.match(macYml, /check-sidecar-license-gate\.mjs --platform macos --require-complete/);

  const rawResolver = extractBetweenMarkers(macYml, "# BEGIN MACOS_META_RESOLVER", "# END MACOS_META_RESOLVER");
  const resolver = stripYamlIndent(rawResolver);

  const runResolver = (env) => {
    const tmp = mkdtempSync(join(tmpdir(), "moss-mac-meta-"));
    const outFile = join(tmp, "gh_output.txt");
    writeFileSync(outFile, "", "utf8");
    try {
      const res = spawnSync(bash, ["-euo", "pipefail", "-c", resolver], {
        env: { ...process.env, GITHUB_OUTPUT: outFile, MOSS_TEST_SKIP_GH_LOOKUP: "1", REPO: "yjdaaa/moss", ...env },
        encoding: "utf8",
      });
      const outputs = Object.fromEntries(
        readFileSync(outFile, "utf8")
          .trim()
          .split("\n")
          .filter(Boolean)
          .map((line) => {
            const idx = line.indexOf("=");
            return [line.slice(0, idx), line.slice(idx + 1)];
          }),
      );
      return { status: res.status, stderr: res.stderr, outputs };
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  };

  // 1. 手动指定历史 release_tag：先绑定 refs/tags/v0.3.2
  const hist = runResolver({ INPUT_TAG: " v0.3.2 ", TRIGGER_REF: "refs/heads/main", INCLUDE_SIDECAR: "false" });
  assert.equal(hist.status, 0, hist.stderr);
  assert.deepEqual(hist.outputs, {
    tag: "v0.3.2",
    version: "0.3.2",
    checkout_ref: "refs/tags/v0.3.2",
    attach_release: "true",
    include_sidecar: "false",
  });

  // 2. 非法标签必须直接拒绝
  for (const badTag of ["latest", "v1.2", "v0.3.2;echo pwn", "0.3.2"]) {
    const bad = runResolver({ INPUT_TAG: badTag, TRIGGER_REF: "refs/heads/main", INCLUDE_SIDECAR: "false" });
    assert.notEqual(bad.status, 0, `非法标签 ${badTag} 必须失败`);
  }

  // 3. 未指定 release_tag 且分支触发：只保留构建产物，不附加 Release
  const branchOnly = runResolver({ INPUT_TAG: "", TRIGGER_REF: "refs/heads/main", INCLUDE_SIDECAR: "false" });
  assert.equal(branchOnly.status, 0, branchOnly.stderr);
  assert.deepEqual(branchOnly.outputs, {
    tag: "",
    version: "",
    checkout_ref: "refs/heads/main",
    attach_release: "false",
    include_sidecar: "false",
  });

  // 4. 标签触发：自动绑定该标签
  const tagTrig = runResolver({ INPUT_TAG: "", TRIGGER_REF: "refs/tags/v0.3.9", INCLUDE_SIDECAR: "true" });
  assert.equal(tagTrig.status, 0, tagTrig.stderr);
  assert.deepEqual(tagTrig.outputs, {
    tag: "v0.3.9",
    version: "0.3.9",
    checkout_ref: "refs/tags/v0.3.9",
    attach_release: "true",
    include_sidecar: "true",
  });
});

test("通过符号链接启动 sidecar 门禁时仍检查并拒绝未闭环许可", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "moss-sidecar-cli-"));
  try {
    const cli = join(dir, "gate.mjs");
    try {
      symlinkSync(join(REPO_ROOT, "scripts/voice-helper/check-sidecar-license-gate.mjs"), cli);
    } catch (error) {
      if (process.platform !== "win32" || error.code !== "EPERM") throw error;
      t.skip("Windows 未允许创建文件符号链接");
      return;
    }
    const run = spawnSync(process.execPath, [cli, "--root", dir, "--platform", "macos", "--require-complete"], { encoding: "utf8" });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stdout, /NV18_SIDECAR_RELEASE_READY=false/);
    assert.match(run.stdout, /ort_candidate_receipt_missing/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("release.yml 的发布说明生成器对超长 CHANGELOG 自动按行截断以避开 GitHub 125000 字符上限", () => {
  const releaseYml = readRepo(".github/workflows/release.yml");
  const rawBlock = extractBetweenMarkers(releaseYml, "# BEGIN RELEASE_NOTES_GENERATOR", "# END RELEASE_NOTES_GENERATOR");
  const dedented = stripYamlIndent(rawBlock);
  const pyMatch = dedented.match(
    /python3 - "\$VERSION" "\$TAG" "\$SIDECAR_READY" "\$GITHUB_REPOSITORY" > release-notes\.md <<'PY'\n([\s\S]*?)\nPY/,
  );
  assert.ok(pyMatch, "应能提取 release.yml 的发布说明生成 Python 脚本");
  const pyCode = pyMatch[1];

  const runNotes = (changelogText, { ver = "0.3.12", tag = "v0.3.12", sidecarReady = "false", repo = "yjdaaa/moss", archived = null } = {}) => {
    const work = mkdtempSync(join(tmpdir(), "moss-notes-"));
    try {
      mkdirSync(join(work, "dist"), { recursive: true });
      writeFileSync(join(work, "CHANGELOG.md"), changelogText);
      if (archived) {
        mkdirSync(join(work, "docs", "changelog"), { recursive: true });
        writeFileSync(join(work, "docs", "changelog", "0.3.md"), archived);
      }
      writeFileSync(join(work, "dist", "SHA256SUMS.txt"), "deadbeef  MOSS_0.3.12_x64-lite-setup.exe\n");
      return spawnSync(python, ["-X", "utf8", "-", ver, tag, sidecarReady, repo], {
        cwd: work,
        input: pyCode,
        encoding: "utf8",
      });
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  };

  // 超长段落（约 19 万字符）必须截断到 125,000 字符以内，同时保留门禁提示、完整 SHA-256 与 CHANGELOG 链接
  const hugeSection = Array.from({ length: 1200 }, (_, i) => `- 第 ${i + 1} 条改动：${"详情说明".repeat(38)}`).join("\n");
  const hugeRes = runNotes(`# Changelog\n\n## [Unreleased]\n\n## [0.3.12] - 2026-11-19\n\n${hugeSection}\n\n## [0.3.11] - 2026-11-07\n- 旧版\n`);
  assert.equal(hugeRes.status, 0, hugeRes.stderr);
  assert.ok(hugeRes.stdout.length < 125_000, `超长发布说明必须小于 125000 字符，实际 ${hugeRes.stdout.length}`);
  assert.match(hugeRes.stdout, /^## MOSS v0\.3\.12/m);
  assert.match(hugeRes.stdout, /完整更新记录见 \[CHANGELOG\.md\]\(https:\/\/github\.com\/yjdaaa\/moss\/blob\/v0\.3\.12\/CHANGELOG\.md\)/);
  assert.match(hugeRes.stdout, /不含离线语音 sidecar/);
  assert.match(hugeRes.stdout, /deadbeef  MOSS_0\.3\.12_x64-lite-setup\.exe/);

  // 正常短段落不应被截断或追加省略提示
  const shortRes = runNotes(`# Changelog\n\n## [0.3.12] - 2026-11-19\n\n- 精简改动\n`, { sidecarReady: "true" });
  assert.equal(shortRes.status, 0, shortRes.stderr);
  assert.match(shortRes.stdout, /- 精简改动/);
  assert.doesNotMatch(shortRes.stdout, /完整更新记录见/);

  // 版本段已被 archive-changelog.mjs 移到 docs/changelog/<主.次>.md 时从归档读取，超长截断链接也指向归档文件
  const archivedRes = runNotes(`# Changelog\n\n## [Unreleased]\n\n- 未发布\n`, {
    archived: `# 归档\n\n## [0.3.12] - 2026-11-19\n\n- 归档里的改动\n\n## [0.3.11] - 2026-11-07\n\n- 更旧\n`,
  });
  assert.equal(archivedRes.status, 0, archivedRes.stderr);
  assert.match(archivedRes.stdout, /- 归档里的改动/);
  assert.doesNotMatch(archivedRes.stdout, /更旧|未发布/);

  const archivedHugeRes = runNotes(`# Changelog\n\n## [Unreleased]\n`, {
    archived: `# 归档\n\n## [0.3.12] - 2026-11-19\n\n${hugeSection}\n`,
  });
  assert.equal(archivedHugeRes.status, 0, archivedHugeRes.stderr);
  assert.match(
    archivedHugeRes.stdout,
    /完整更新记录见 \[docs\/changelog\/0\.3\.md\]\(https:\/\/github\.com\/yjdaaa\/moss\/blob\/v0\.3\.12\/docs\/changelog\/0\.3\.md\)/,
  );

  // 已存在 Release 重跑覆盖上传资产时，必须同步更新正文 release-notes.md（含最新 SHA-256 校验表）
  assert.match(
    releaseYml,
    /if gh release view "\$TAG" >\/dev\/null 2>&1; then\s+gh release upload "\$TAG" "\$\{ASSETS\[@\]\}" --clobber\s+gh release edit "\$TAG" --notes-file release-notes\.md/,
    "重跑覆盖已有 Release 资产后须同步更新发布说明正文",
  );
});

test("打包与发版脚本里写死的 Rust 源码路径都存在（模块拆分后不留旧路径）", async () => {
  const { readdirSync, existsSync } = await import("node:fs");
  const roots = ["scripts", ".github/workflows"];
  const files = roots.flatMap((root) =>
    readdirSync(join(REPO_ROOT, root), { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile() && /\.(sh|ps1|mjs|py|yml)$/.test(entry.name))
      .map((entry) => join(entry.parentPath ?? entry.path, entry.name))
      .filter((path) => !path.includes(`${join("scripts", "tests")}`)),
  );
  const missing = [];
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    for (const [path] of text.matchAll(/\b(?:crates|apps)\/[A-Za-z0-9_./-]+\.rs\b/g)) {
      if (!existsSync(join(REPO_ROOT, path))) missing.push(`${file.slice(REPO_ROOT.length + 1)} -> ${path}`);
    }
  }
  assert.ok(files.length > 10, "应扫描到打包与发版脚本");
  assert.deepEqual(missing, []);
});

test("两个平台都把 nextest 过滤条件作为单个参数传入归档测试", () => {
  const ci = readRepo(".github/workflows/ci.yml");
  assert.equal(ci.split("test-filter: $" + "{{ needs.changes.outputs.rust_filter }}").length - 1, 2);
  const tests = readRepo(".github/workflows/rust-tests.yml");
  assert.match(tests, /TEST_FILTER: .*inputs\.test-filter \|\| 'all\(\)'/);
  assert.match(tests, /-E "\$TEST_FILTER"\s+--partition slice:/);
});

test("只有私有仓库 main 推送且管理员显式启用时才用专用机", () => {
  const ci = readRepo(".github/workflows/ci.yml");
  const restricted = /github\.event\.repository\.private == true && github\.event_name == 'push' &&\s+github\.ref == 'refs\/heads\/main' && vars\.MOSS_SELF_HOSTED_(MACOS|WINDOWS) == '1' &&\s+'\["self-hosted","(macOS|Windows)","(ARM64|X64)","moss-ci"\]' \|\| '\["(macos|windows)-latest"\]'/g;
  assert.deepEqual([...ci.matchAll(restricted)].map((m) => m.slice(1)), [
    ["MACOS", "macOS", "ARM64", "macos"], ["WINDOWS", "Windows", "X64", "windows"],
  ]);
  assert.equal(ci.match(/moss-target-/g).length, 4);
  assert.match(ci, /windows-test:[\s\S]*?Windows Defender\s+if: runner.environment == 'github-hosted'/);
  for (const name of ["release", "release-macos", "warm-release", "rust-tests", "rust-archive", "ci-fix"]) {
    assert.doesNotMatch(readRepo(".github/workflows/" + name + ".yml"), /self-hosted/);
  }
});

test("预热与正式 macOS 发布共用双架构缓存，不签名、不发布", () => {
  const warm = readRepo(".github/workflows/warm-release.yml");
  const release = extractBetweenMarkers(readRepo(".github/workflows/release.yml"), "  macos-build:", "  macos-universal:");
  for (const line of ["target: [aarch64-apple-darwin, x86_64-apple-darwin]", "prefix-key: v1-rust",
    "shared-key: macos-release-$" + "{{ matrix.target }}", 'CARGO_INCREMENTAL: "0"', "cargo tauri build --no-bundle"]) {
    assert.ok(warm.includes(line) && release.includes(line), line);
  }
  assert.match(warm, /contents: read[\s\S]*if: github\.ref == 'refs\/heads\/main'/);
  assert.match(warm, /if: steps.deps.outputs.cache-hit != 'true'[\s\S]*npm --prefix frontend run build/);
  assert.doesNotMatch(warm, /secrets\.|contents: write|upload-artifact|pull_request|gh release|moss-voice-local/);
});
