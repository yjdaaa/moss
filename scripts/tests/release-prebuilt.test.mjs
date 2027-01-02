// 预打包复用、核验、签名与打标签脚本的场景测试（发布流程见 docs/developer/packaging-install.md §7）。
import test from "node:test";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { isNextVersion, planBump } from "../bump-version.mjs";
import { classifyChangedFiles } from "../ci-changes.mjs";
import {
  ciProblems, createManifest, expectedFiles, findPrebuilt, manifestArtifactName, readProjectVersion, verifyManifest, waitForCi,
} from "../release-prebuilt.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const readRepo = (rel) => readFileSync(join(ROOT, rel), "utf8").replaceAll("\r\n", "\n");
const REPO = "owner/moss";
const COMMIT = "a".repeat(40);
const VERSION = "1.2.3";
const POSIX_ONLY = { skip: process.platform === "win32" };

const goodRun = (over = {}) => ({
  id: 7, path: ".github/workflows/prebuild-release.yml@main", event: "push", head_branch: "main", head_sha: COMMIT,
  status: "completed", conclusion: "success",
  repository: { full_name: REPO }, head_repository: { full_name: REPO }, ...over,
});
const goodArtifacts = (version = VERSION, sidecar = false) => [
  "release-frontend-dist", manifestArtifactName(version), "asset-windows-lite", "asset-macos-universal", "asset-android-apk",
  ...(sidecar ? ["asset-windows-offline-voice"] : []),
].map((name) => ({ name, expired: false }));

function lookup(runs, artifacts = goodArtifacts(), sidecarReady = false) {
  return findPrebuilt({ repo: REPO, commit: COMMIT, version: VERSION, sidecarReady }, async (path) =>
    path.includes("/artifacts") ? { artifacts } : { workflow_runs: runs });
}

function tempDir(t) {
  const dir = mkdtempSync(join(tmpdir(), "moss-prebuilt-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function makeDist(t, sidecarReady = false) {
  const dir = tempDir(t);
  for (const name of expectedFiles(VERSION, sidecarReady)) writeFileSync(join(dir, name), `bytes of ${name}`);
  return dir;
}

/** 异步执行，避免阻塞同进程里的模拟接口。 */
function run(command, args, options) {
  return new Promise((done, fail) => {
    const child = spawn(command, args, options);
    let out = "";
    child.stdout.on("data", (chunk) => { out += chunk; });
    child.stderr.on("data", (chunk) => { out += chunk; });
    child.on("error", fail);
    child.on("close", (status) => done({ status, out }));
  });
}

const ciRun = (over = {}) => goodRun({ id: 8, path: ".github/workflows/ci.yml", ...over });

async function fakeGithub(t, { runs = [], ciRuns = [], artifacts = goodArtifacts(), status = 200 }) {
  const server = createServer((req, res) => {
    res.writeHead(status, { "Content-Type": "application/json" });
    res.end(JSON.stringify(req.url.includes("/artifacts") ? { artifacts }
      : { workflow_runs: req.url.includes("/workflows/ci.yml/") ? ciRuns : runs }));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  return `http://127.0.0.1:${server.address().port}`;
}

test("预打包命中：同仓库、指定工作流、main 推送、成功、提交与版本一致才复用", async () => {
  assert.deepEqual(await lookup([goodRun()]), { runId: "7", reasons: [] });
  assert.equal((await lookup([goodRun({ id: 9, conclusion: "failure" }), goodRun()])).runId, "7", "跳过失败的重复运行");
  assert.equal((await lookup([goodRun()], goodArtifacts(VERSION, true), true)).runId, "7");
});

test("未命中、仍在运行、失败、提交不符、PR、fork、别的工作流都回退到从源码编译", async () => {
  const cases = [
    [[], /没有预打包记录/],
    [[goodRun({ status: "in_progress", conclusion: null })], /仍在运行或排队/],
    [[goodRun({ status: "queued", conclusion: null })], /仍在运行或排队/],
    [[goodRun({ conclusion: "failure" })], /未成功（failure）/],
    [[goodRun({ conclusion: "cancelled" })], /未成功（cancelled）/],
    [[goodRun({ head_sha: "b".repeat(40) })], /提交与标签不同/],
    [[goodRun({ event: "pull_request" })], /不是 main 分支的推送/],
    [[goodRun({ event: "workflow_dispatch" })], /不是 main 分支的推送/],
    [[goodRun({ head_branch: "feature" })], /不是 main 分支的推送/],
    [[goodRun({ head_repository: { full_name: "fork/moss" } })], /来自其他仓库/],
    [[goodRun({ head_repository: null })], /来自其他仓库/],
    [[goodRun({ path: ".github/workflows/ci.yml" })], /不是指定的工作流/],
  ];
  for (const [runs, reason] of cases) {
    const result = await lookup(runs);
    assert.equal(result.runId, "", String(reason));
    assert.match(result.reasons.join("\n"), reason);
  }
});

test("发版门禁：同一提交在 main 上的全量 CI 成功才放行，接口报错不当作通过", async (t) => {
  const problems = (runs) => ciProblems({ repo: REPO, commit: COMMIT }, async () => ({ workflow_runs: runs }));
  assert.deepEqual(await problems([ciRun()]), []);
  assert.deepEqual(await problems([ciRun({ id: 9, conclusion: "failure" }), ciRun()]), [], "重跑成功即放行");
  for (const [runs, reason] of [
    [[], /没有全量 CI 记录/],
    [[ciRun({ status: "in_progress", conclusion: null })], /仍在运行或排队/],
    [[ciRun({ conclusion: "failure" })], /未成功（failure）/],
    [[ciRun({ head_sha: "b".repeat(40) })], /提交与标签不同/],
    [[ciRun({ event: "pull_request" })], /不是 main 分支的推送/],
    [[goodRun()], /不是指定的工作流/],
  ]) assert.match((await problems(runs)).join("\n"), reason);

  const check = async (github) => run(process.execPath, [join(ROOT, "scripts/release-prebuilt.mjs"), "check-ci", "--repo", REPO, "--commit", COMMIT], {
    env: { ...process.env, GITHUB_API_URL: await fakeGithub(t, github), GH_TOKEN: "", GITHUB_ACTIONS: "" },
  });
  const [passed, failed, broken] = await Promise.all([
    check({ ciRuns: [ciRun()] }), check({ ciRuns: [ciRun({ conclusion: "failure" })] }), check({ status: 500 }),
  ]);
  assert.deepEqual([passed.status, failed.status, broken.status], [0, 3, 1], failed.out + broken.out);

  const prepare = readRepo(".github/workflows/release.yml").split("\n  build:\n")[0];
  const gate = prepare.split("\n      - ").find((step) => step.includes("release-prebuilt.mjs check-ci"));
  assert.match(gate, /if: github\.event_name == 'push'\n/);
  assert.doesNotMatch(gate, /continue-on-error|\|\|/);
});

test("预打包先等全量 CI：通过才打包，失败不打，没记录或接口故障继续等，始终无结论则报错", async () => {
  const wait = (answers) => {
    let at = 0;
    return waitForCi({ repo: REPO, commit: COMMIT }, async () => {
      const answer = answers[at++];
      if (answer instanceof Error) throw answer;
      return { workflow_runs: answer };
    }, { attempts: answers.length, pause: async () => {} });
  };
  const pending = [ciRun({ status: "in_progress", conclusion: null })];
  assert.equal(await wait([[], pending, new Error("HTTP 502"), [ciRun()]]), true);
  assert.equal(await wait([pending, [ciRun({ conclusion: "failure" })]]), false);
  assert.equal(await wait([[ciRun({ conclusion: "cancelled" })]]), false);
  await assert.rejects(wait([[], pending]), /等不到全量 CI 的结论：仍在运行/);
});

test("版本不符、产物过期、缺少某个平台的包都回退到从源码编译", async () => {
  const expired = goodArtifacts().map((item) => ({ ...item, expired: true }));
  const cases = [
    [goodArtifacts("1.2.2"), false, /版本不符：预打包是 1\.2\.2，标签是 1\.2\.3/],
    [expired, false, /产物已过期/],
    [goodArtifacts().filter((item) => item.name !== "asset-android-apk"), false, /缺少产物：asset-android-apk/],
    [goodArtifacts(), true, /缺少产物：asset-windows-offline-voice/],
  ];
  for (const [artifacts, sidecar, reason] of cases) {
    const result = await lookup([goodRun()], artifacts, sidecar);
    assert.equal(result.runId, "", String(reason));
    assert.match(result.reasons.join("\n"), reason);
  }
});

test("核验：内容未变才放行；校验和、版本、提交、许可结论或文件集合不符都停止", async (t) => {
  const dir = makeDist(t);
  const target = { dir, commit: COMMIT, version: VERSION, sidecarReady: false };
  const manifest = await createManifest(target);
  await verifyManifest({ ...target, manifest });

  await assert.rejects(verifyManifest({ ...target, manifest, version: "1.2.4" }), /版本不符/);
  await assert.rejects(verifyManifest({ ...target, manifest, commit: "b".repeat(40) }), /提交不符/);
  await assert.rejects(verifyManifest({ ...target, manifest, sidecarReady: true }), /许可门禁结论不符/);
  await assert.rejects(verifyManifest({ ...target, manifest: { ...manifest, files: manifest.files.slice(1) } }), /产物清单不符/);

  const apk = join(dir, `MOSS_${VERSION}_android_aarch64-unsigned.apk`);
  const original = readFileSync(apk);
  const tampered = Buffer.from(original);
  tampered[0] ^= 1;
  writeFileSync(apk, tampered);
  await assert.rejects(verifyManifest({ ...target, manifest }), /SHA-256 校验和不符：.*unsigned\.apk/);
  writeFileSync(apk, original);

  writeFileSync(join(dir, "extra.exe"), "x");
  await assert.rejects(verifyManifest({ ...target, manifest }), /产物清单不符/);
});

test("许可门禁未通过时，混入离线语音、对应源码或 macOS 更新包都无法写出清单", async (t) => {
  const ordinary = expectedFiles(VERSION, false);
  const gated = expectedFiles(VERSION, true).filter((name) => !ordinary.includes(name));
  assert.deepEqual(gated, [
    "MOSS_1.2.3_macos_universal.app.tar.gz", "MOSS_1.2.3_x64-offline-voice-setup.exe", "moss-voice-local-1.2.3-gpl-source.zip",
  ]);
  for (const leaked of gated) {
    const dir = makeDist(t);
    writeFileSync(join(dir, leaked), "x");
    await assert.rejects(createManifest({ dir, commit: COMMIT, version: VERSION, sidecarReady: false }), /产物清单不符/);
  }
  const empty = makeDist(t);
  writeFileSync(join(empty, ordinary[0]), "");
  await assert.rejects(createManifest({ dir: empty, commit: COMMIT, version: VERSION, sidecarReady: false }), /空文件/);
});

test("标签流程的查找步骤：命中写出运行编号，未命中正常回退，接口报错停止", POSIX_ONLY, async (t) => {
  const yaml = readRepo(".github/workflows/release.yml");
  const shell = yaml.split("# BEGIN PREBUILT_LOOKUP\n")[1].split("# END PREBUILT_LOOKUP")[0];
  const cwd = tempDir(t);
  symlinkSync(ROOT, join(cwd, "release-tools"));
  const step = async (api) => {
    const outputFile = join(cwd, "output");
    writeFileSync(outputFile, "");
    const result = await run("bash", ["-eo", "pipefail", "-c", shell], {
      cwd,
      env: {
        PATH: process.env.PATH, GITHUB_API_URL: api, GITHUB_OUTPUT: outputFile, GITHUB_REPOSITORY: REPO,
        COMMIT, VERSION, SIDECAR_READY: "false",
      },
    });
    return { ...result, output: readFileSync(outputFile, "utf8") };
  };
  const hit = await step(await fakeGithub(t, { runs: [goodRun()] }));
  assert.deepEqual([hit.status, hit.output], [0, "run_id=7\n"], hit.out);
  const miss = await step(await fakeGithub(t, { runs: [] }));
  assert.deepEqual([miss.status, miss.output], [0, "run_id=\n"], miss.out);
  assert.match(miss.out, /改为从源码完整编译/);
  const broken = await step(await fakeGithub(t, { status: 500 }));
  assert.equal(broken.status, 1, broken.out);
  assert.match(broken.out, /HTTP 500/);
  assert.equal(broken.output, "");
});

const CERT = "fixture certificate";
const CERT_SHA = createHash("sha256").update(CERT).digest("hex");

/** 用假的 keytool / zipalign / apksigner / cargo-tauri 跑真实签名脚本。 */
function signRelease(t, { sidecar = false, env = {}, prepare = () => {} } = {}) {
  const dist = makeDist(t, sidecar);
  const root = tempDir(t);
  const bin = join(root, "bin");
  const log = join(root, "calls.log");
  const tool = (path, body) => {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, `#!/usr/bin/env bash\necho "$(basename "$0") $*" >> "$CALLS"\n${body}\n`, { mode: 0o755 });
  };
  const tools = (version) => join(root, "sdk/build-tools", version);
  tool(join(bin, "keytool"), '[[ "$KEY_PASSWORD" == right ]] || exit 1\nprintf "%s" "$FAKE_CERT" > "${@: -1}"');
  tool(join(bin, "cargo-tauri"), 'echo "updates-step sees keystore=[${KEYSTORE_B64:-}]" >> "$CALLS"\necho sig | base64 > "${@: -1}.sig"');
  tool(join(bin, "minisign"), 'printf "timestamp:1\\tfile:x\\tversion:%s\\n" "$FAKE_SIGNED_VERSION"');
  tool(join(tools("36.0.0"), "zipalign"), '[[ "$1" == -c ]] || cp "${@: -2:1}" "${@: -1}"');
  tool(join(tools("36.0.0"), "apksigner"), [
    'if [[ "$1" == sign ]]; then while [[ "$1" != --out ]]; do shift; done; { echo signed; cat "$3"; } > "$2"; exit; fi',
    '[[ "$1" == verify && "$2" == --print-certs ]] || exit 2',
    'printf "%s\\n" "$FAKE_SIGNERS"; exit "$FAKE_VERIFY_EXIT"',
  ].join("\n"));
  // 37 改了输出格式，必须仍用固定的 36.0.0
  tool(join(tools("37.0.0"), "apksigner"), "exit 9");
  prepare(root);
  const common = { PATH: `${bin}${delimiter}${process.env.PATH}`, TMPDIR: root, CALLS: log };
  const stepEnv = {
    android: {
      ANDROID_HOME: join(root, "sdk"), ANDROID_RELEASE_BUILD_TOOLS: "36.0.0",
      KEYSTORE_B64: Buffer.from("keystore").toString("base64"), KEY_ALIAS: "moss", KEY_PASSWORD: "right",
      FAKE_CERT: CERT, FAKE_VERIFY_EXIT: "0", FAKE_SIGNERS: `Signer #1 certificate SHA-256 digest: ${CERT_SHA.toUpperCase()}`,
    },
    updates: { TAURI_SIGNING_PRIVATE_KEY: "updater-key", FAKE_SIGNED_VERSION: VERSION },
  };
  // 与工作流一样分两个进程，各自只有自己的密钥
  const step = (mode, ...args) => spawnSync("bash", [join(ROOT, "scripts/sign-release-assets.sh"), mode, dist, VERSION, ...args], {
    encoding: "utf8", env: { ...common, ...stepEnv[mode], ...env },
  });
  let result = step("android");
  if (result.status === 0) result = step("updates", String(sidecar), join(ROOT, "apps/desktop/src-tauri/updater-pubkey.txt"));
  return {
    ...result, dist, files: readdirSync(dist).sort(),
    calls: existsSync(log) ? readFileSync(log, "utf8") : "",
    leftovers: readdirSync(root).filter((name) => name.startsWith("tmp")),
  };
}

test("签名：先对齐再签 APK，再给更新包签名，未签名 APK 和临时密钥库都不留下", POSIX_ONLY, (t) => {
  const done = signRelease(t);
  assert.equal(done.status, 0, done.stderr);
  assert.deepEqual(done.files, [
    "MOSS_1.2.3_android_aarch64.apk", "MOSS_1.2.3_android_aarch64.apk.sig", "MOSS_1.2.3_macos_universal.dmg",
    "MOSS_1.2.3_windows_x64_portable.exe", "MOSS_1.2.3_x64-lite-setup.exe", "MOSS_1.2.3_x64-lite-setup.exe.sig",
  ]);
  assert.match(readFileSync(join(done.dist, "MOSS_1.2.3_android_aarch64.apk"), "utf8"), /^signed\nbytes of/);
  assert.equal(done.calls.match(/updates-step sees keystore=\[\]/g).length, 2);
  assert.deepEqual(done.calls.trim().split("\n").filter((line) => !line.startsWith("updates-step")).map((line) => line.split(" ").slice(0, 2).join(" ")), [
    "keytool -exportcert", "zipalign -P", "zipalign -c", "apksigner sign", "apksigner verify",
    "cargo-tauri signer", "minisign -V", "cargo-tauri signer", "minisign -V",
  ]);
  assert.equal(done.calls.match(/signer sign --app-version 1\.2\.3 /g).length, 2);
  assert.doesNotMatch(done.calls + done.stdout + done.stderr, /right|updater-key/, "密码与私钥不得出现在命令行或日志");
  assert.deepEqual(done.leftovers, []);

  const full = signRelease(t, { sidecar: true });
  assert.equal(full.status, 0, full.stderr);
  assert.deepEqual(full.files.filter((name) => name.endsWith(".sig")), [
    "MOSS_1.2.3_android_aarch64.apk.sig", "MOSS_1.2.3_macos_universal.app.tar.gz.sig",
    "MOSS_1.2.3_x64-lite-setup.exe.sig", "MOSS_1.2.3_x64-offline-voice-setup.exe.sig",
  ]);

  const noUpdater = signRelease(t, { env: { TAURI_SIGNING_PRIVATE_KEY: "" } });
  assert.equal(noUpdater.status, 0, noUpdater.stderr);
  assert.ok(noUpdater.files.includes("MOSS_1.2.3_android_aarch64.apk"));
  assert.equal(noUpdater.files.some((name) => name.endsWith(".sig")), false, "未配置更新私钥时只发普通安装包");
});

test("签名：缺密钥、密码错误、证书不符、多个签名者或缺工具都停止", POSIX_ONLY, (t) => {
  const signer = (id, hash) => `Signer #${id} certificate SHA-256 digest: ${hash}`;
  const cases = [
    [{ env: { KEYSTORE_B64: "" } }, /requires fixed signing secrets/],
    [{ env: { KEY_ALIAS: " " } }, /requires fixed signing secrets/],
    [{ env: { KEY_PASSWORD: "" } }, /requires fixed signing secrets/],
    [{ env: { KEY_PASSWORD: "wrong" } }, /Failed to validate/],
    [{ env: { FAKE_SIGNERS: signer(1, "b".repeat(64)) } }, new RegExp(`Expected certificate SHA-256: ${CERT_SHA}\nAPK certificate SHA-256: b{64}\n`)],
    [{ env: { FAKE_SIGNERS: "" } }, /APK certificate SHA-256: <missing>/],
    [{ env: { FAKE_SIGNERS: `${signer(1, CERT_SHA)}\n${signer(2, CERT_SHA)}` } }, /does not match/],
    [{ env: { FAKE_VERIFY_EXIT: "1" } }, /^$/],
    [{ prepare: (root) => rmSync(join(root, "sdk"), { recursive: true }) }, /zipalign is required/],
  ];
  for (const [options, reason] of cases) {
    const failed = signRelease(t, options);
    assert.notEqual(failed.status, 0, String(reason));
    assert.match(failed.stderr, reason);
    assert.equal(failed.files.includes("MOSS_1.2.3_android_aarch64.apk"), false, "失败时不得留下可发布的 APK");
    assert.deepEqual(failed.leftovers, []);
  }
});

const hasTool = (name) => !spawnSync(name, ["-h"]).error;
const REAL_SIGNING = { skip: !(hasTool("cargo-tauri") && hasTool("minisign")) && "未安装 cargo-tauri 或 minisign" };

test("更新签名真实验证：配对密钥通过；另一把有效私钥、版本不符、签后被改都停止", REAL_SIGNING, (t) => {
  const dir = tempDir(t);
  const key = (name) => {
    const made = spawnSync("cargo-tauri", ["signer", "generate", "-w", join(dir, name), "-p", "throwaway"], { env: { ...process.env, CI: "true" }, encoding: "utf8" });
    assert.equal(made.status, 0, made.stderr);
    writeFileSync(join(dir, `${name}.txt`), `# 注释\n\n${readFileSync(join(dir, `${name}.pub`), "utf8").trim()}\n`);
    return readFileSync(join(dir, name), "utf8").trim();
  };
  const [ours, foreign] = [key("ours"), key("foreign")];
  const real = spawnSync("bash", ["-c", "command -v cargo-tauri"], { encoding: "utf8" }).stdout.trim();
  const sign = (secret, wrapper) => {
    const dist = makeDist(t, true);
    writeFileSync(join(dist, "MOSS_1.2.3_android_aarch64.apk"), "signed apk");
    const bin = tempDir(t);
    if (wrapper) writeFileSync(join(bin, "cargo-tauri"), `#!/usr/bin/env bash\nset -e\nREAL=${JSON.stringify(real)}\n${wrapper}\n`, { mode: 0o755 });
    return spawnSync("bash", [join(ROOT, "scripts/sign-release-assets.sh"), "updates", dist, VERSION, "true", join(dir, "ours.txt")], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}${delimiter}${process.env.PATH}`, TAURI_SIGNING_PRIVATE_KEY: secret, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "throwaway" },
    });
  };
  const good = sign(ours);
  assert.equal(good.status, 0, good.stderr);
  const cases = [
    [sign(foreign), /does not verify with the update public key/],
    [sign(ours, '"$REAL" signer sign --app-version 1.2.2 "${@: -1}"'), /bound to version '1\.2\.2', expected '1\.2\.3'/],
    [sign(ours, '"$REAL" signer sign "${@: -1}"'), /bound to version '<missing>'/],
    [sign(ours, '"$REAL" "$@"\necho x >> "${@: -1}"'), /does not verify with the update public key/],
  ];
  for (const [failed, reason] of cases) {
    assert.equal(failed.status, 1, String(reason));
    assert.match(failed.stderr, reason);
  }
});

test("标签源码的版本与标签不一致时在编译前停止，并指明手动入口", (t) => {
  const root = tempDir(t);
  const conf = join(root, "apps/desktop/src-tauri/tauri.conf.json");
  mkdirSync(dirname(conf), { recursive: true });
  writeFileSync(conf, JSON.stringify({ version: "0.3.7" }));
  const check = (version) => spawnSync(process.execPath, [join(ROOT, "scripts/release-prebuilt.mjs"), "check-version", "--root", root, "--version", version], { encoding: "utf8" });
  assert.equal(check("0.3.7").status, 0);
  const old = check("0.3.11");
  assert.equal(old.status, 1);
  assert.match(old.stderr, /标签版本 0\.3\.11 与该提交 tauri\.conf\.json 的版本 0\.3\.7 不一致[\s\S]*release-macos\.yml/);
  const prepare = readRepo(".github/workflows/release.yml").split("\n  build:\n")[0];
  assert.ok(prepare.indexOf("release-prebuilt.mjs check-version") < prepare.indexOf("release-prebuilt.mjs find"));
});

test("预打包与共用构建不读密钥、只有只读权限；签名密钥只交给标签流程的签名步骤", () => {
  const prebuild = readRepo(".github/workflows/prebuild-release.yml");
  const build = readRepo(".github/workflows/build-release.yml");
  const release = readRepo(".github/workflows/release.yml");
  for (const yaml of [prebuild, build]) {
    assert.doesNotMatch(yaml, /secrets\.|secrets: *inherit|: write|SIGNING|gh release|self-hosted|inc-v1-/);
    assert.match(yaml, /\npermissions:\n {2}contents: read\n\n/);
  }
  // 只读令牌仅供等待 CI 的任务查询运行记录，编译任务拿不到
  assert.doesNotMatch(build, /github\.token/);
  const [waiting, packaging] = prebuild.split("\n  build:\n");
  assert.match(waiting, /permissions:\n {6}contents: read\n {6}actions: read\n/);
  assert.doesNotMatch(packaging, /github\.token|permissions:/);
  assert.match(packaging, /needs: version\n {4}if: needs\.version\.outputs\.passed == 'true'\n/);
  assert.match(build, /\non:\n {2}workflow_call:\n/);
  assert.doesNotMatch(build, /\n {2}(push|pull_request|workflow_dispatch):/);
  assert.match(prebuild, /\non:\n {2}push:\n {4}branches: \[main\]\n/);
  assert.doesNotMatch(prebuild, /pull_request|workflow_dispatch/);
  assert.match(packaging, /concurrency:\n {6}group: prebuild-release\n {6}cancel-in-progress: false\n/);
  for (const yaml of [prebuild, release]) assert.match(yaml, /uses: \.\/\.github\/workflows\/build-release\.yml\n/);

  assert.match(release, /\npermissions:\n {2}contents: read\n\n/);
  assert.equal(release.match(/: write/g).length, 1, "只有发布任务能写 Release");
  assert.doesNotMatch(release, /secrets: *inherit/);
  const publish = release.split("\n  publish:\n")[1];
  const steps = publish.split("\n      - ").filter((step) => step.includes("secrets."));
  assert.deepEqual(steps.map((step) => [step.split("\n")[0], step.match(/secrets\.\w+/g)]), [
    ["name: Sign Android APK", ["secrets.ANDROID_KEYSTORE_BASE64", "secrets.ANDROID_KEY_ALIAS", "secrets.ANDROID_KEY_PASSWORD"]],
    ["name: Sign & verify in-app update packages", ["secrets.TAURI_SIGNING_PRIVATE_KEY", "secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD"]],
  ]);
  for (const step of steps) assert.doesNotMatch(step, /sdkmanager|apt-get|uses:/, "拿到密钥的步骤不安装任何东西");
  // 准备阶段只取“是否配置”的布尔值
  assert.match(release.split("\n  build:\n")[0], /CONFIGURED: \$\{\{ secrets\.ANDROID_KEYSTORE_BASE64 != '' && secrets\.ANDROID_KEY_ALIAS != '' && secrets\.ANDROID_KEY_PASSWORD != '' \}\}/);
});

test("发布顺序固定为核验产物、核对标签、签名、清单、发布；同一标签不并行发布", () => {
  const release = readRepo(".github/workflows/release.yml");
  const order = ["release-prebuilt.mjs verify", "publish-release.mjs check-tag", "sign-release-assets.sh android", "sign-release-assets.sh updates",
    "# BEGIN LATEST_JSON_GENERATOR", "sha256sum *", "publish-release.mjs publish"]
    .map((text) => release.indexOf(text));
  assert.ok(order.every((at, i) => at > (order[i - 1] ?? 0)), String(order));
  assert.match(release, /concurrency:\n {2}group: release-\$\{\{ inputs\.tag \|\| github\.ref_name \}\}\n {2}cancel-in-progress: false/);
  assert.match(release, /if: needs\.prepare\.outputs\.prebuilt_run_id == ''/);
  assert.match(release, /needs\.prepare\.result == 'success' &&\s+\(needs\.build\.result == 'success' \|\|\s+\(needs\.build\.result == 'skipped' && needs\.prepare\.outputs\.prebuilt_run_id != ''\)\)/);
  assert.equal(release.split("run-id: ${{ needs.prepare.outputs.prebuilt_run_id || github.run_id }}").length - 1, 2);
});

test("纯文档推送不打包，更新记录例外，其余与 CI 的文档判断一致", () => {
  const yaml = readRepo(".github/workflows/prebuild-release.yml");
  const patterns = [...yaml.split("    paths:\n")[1].split("\n\n")[0].matchAll(/- '(.+)'/g)].map((m) => m[1]);
  // GitHub 规则：* 不跨目录，** 匹配任意路径，后写的规则覆盖先写的
  const matches = (file, glob) => new RegExp(`^${glob.replace(/[.]/g, "\\.").replace(/\*+/g, (stars) => (stars.length > 1 ? ".*" : "[^/]*"))}$`).test(file);
  const triggers = (file) => patterns.reduce((on, pattern) =>
    matches(file, pattern.replace(/^!/, "")) ? !pattern.startsWith("!") : on, false);
  for (const file of ["CHANGELOG.md", "docs/changelog/0.7.md"]) assert.equal(triggers(file), true, file);
  for (const file of ["README.md", "docs/README.md", "docs/developer/safety.md", ".gitignore", ".editorconfig", "LICENSE", "LICENSE.txt",
    "THIRD_PARTY_NOTICES.md", "crates/laser-api/src/lib.rs", "apps/moss-voice-local/README.md", "frontend/package.json", "Cargo.lock",
    ".github/workflows/build-release.yml", "scripts/release-prebuilt.mjs"]) {
    assert.equal(triggers(file), !classifyChangedFiles([file]).docs_only, file);
  }
});

test("提升版本：只接受更大的 X.Y.Z，四个版本文件各恰好改一处", () => {
  for (const [next, ok] of [["0.7.1", true], ["0.8.0", true], ["1.0.0", true], ["0.7.0", false], ["0.6.9", false], ["0.7", false], ["v0.7.1", false], ["", false]]) {
    assert.equal(isNextVersion("0.7.0", next), ok, next);
  }
  const current = readProjectVersion();
  const plan = planBump(ROOT, current, "99.0.0");
  assert.equal(plan.length, 4);
  for (const [path, text] of plan) {
    const before = readFileSync(path, "utf8").replaceAll("\r\n", "\n").split("\n");
    const changed = text.split("\n").filter((line, i) => line !== before[i]);
    assert.equal(changed.length, 1, path);
    assert.match(changed[0], /version"?\s*[=:]\s*"99\.0\.0"/);
  }
  assert.throws(() => planBump(ROOT, "98.0.0", "99.0.0"), /应恰好有一处版本/);
});

const powershell = ["pwsh", ...(process.platform === "win32" ? ["powershell"] : [])]
  .find((name) => spawnSync(name, ["-NoProfile", "-Command", "exit 0"]).status === 0);

test("release-tag.ps1：CI 通过且就绪才打标签，未就绪须显式放行，版本不一致与重复标签报错", { skip: !powershell && "未安装 PowerShell" }, async (t) => {
  const dir = tempDir(t);
  const work = join(dir, "work");
  const origin = join(dir, "origin.git");
  const env = { ...process.env, GIT_CONFIG_GLOBAL: join(dir, "no-gitconfig"), GIT_CONFIG_NOSYSTEM: "1" };
  const git = (...args) => {
    const result = spawnSync("git", args, { cwd: work, encoding: "utf8", env });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  for (const rel of ["scripts/release-tag.ps1", "scripts/release-prebuilt.mjs", "scripts/flaky-tests.mjs", "scripts/ci-fix-plan.mjs", "scripts/github-annotations.mjs", "scripts/voice-helper/check-sidecar-license-gate.mjs"]) {
    mkdirSync(dirname(join(work, rel)), { recursive: true });
    copyFileSync(join(ROOT, rel), join(work, rel));
  }
  const conf = join(work, "apps/desktop/src-tauri/tauri.conf.json");
  mkdirSync(dirname(conf), { recursive: true });
  writeFileSync(conf, JSON.stringify({ version: VERSION }));
  assert.equal(spawnSync("git", ["init", "--bare", "-q", origin]).status, 0);
  git("init", "-q", "-b", "main");
  git("config", "user.name", "test");
  git("config", "user.email", "test@example.invalid");
  git("config", "remote.origin.url", `https://github.com/${REPO}.git`);
  // 推送地址固定为本地裸仓库，并屏蔽本机全局 git 配置，保证不访问网络
  git("config", "remote.origin.pushurl", origin);
  git("add", "-A");
  git("commit", "-qm", "init");
  const head = git("rev-parse", "HEAD");
  const release = (api, ...args) => run(powershell, ["-NoProfile", "-File", join(work, "scripts/release-tag.ps1"), ...args], {
    cwd: work, env: { ...env, GITHUB_API_URL: api, GH_TOKEN: "", GITHUB_OUTPUT: "", NO_COLOR: "1" },
  });
  const tags = () => spawnSync("git", ["tag"], { cwd: origin, encoding: "utf8" }).stdout.trim();

  const ciRuns = [ciRun({ head_sha: head })];
  const ready = await fakeGithub(t, { runs: [goodRun({ head_sha: head })], ciRuns });
  const pending = await fakeGithub(t, { runs: [goodRun({ head_sha: head, status: "in_progress" })], ciRuns });
  const red = await fakeGithub(t, { runs: [goodRun({ head_sha: head })], ciRuns: [ciRun({ head_sha: head, conclusion: "failure" })] });

  // 三个只读调用互不影响，并行执行
  const [mismatch, dry, next] = await Promise.all([
    release(ready, "-Version", "9.9.9"), release(ready, "-DryRun"), release(ready, "-BumpNext", "-DryRun"),
  ]);
  assert.match(next.out, /next version 1\.2\.3 -> 1\.2\.4/);
  assert.notEqual(mismatch.status, 0);
  assert.match(mismatch.out, /Version mismatch/);

  assert.equal(dry.status, 0, dry.out);
  assert.match(dry.out, /READY for v1\.2\.3[\s\S]*passed only on retry[\s\S]*DRY RUN/);
  assert.equal(spawnSync("git", ["branch"], { cwd: origin, encoding: "utf8" }).stdout, "", "预览不推送");

  const waiting = await release(pending);
  assert.notEqual(waiting.status, 0);
  assert.match(waiting.out, /NOT READY[\s\S]*was NOT created/);
  assert.equal(tags(), "");

  const blocked = await release(red, "-AllowSourceBuild");
  assert.notEqual(blocked.status, 0);
  assert.match(blocked.out, /Full CI has NOT passed[\s\S]*was NOT created/);
  assert.equal(tags(), "", "CI 没通过时，放行源码编译也不能打标签");

  const tagged = await release(ready);
  assert.equal(tagged.status, 0, tagged.out);
  assert.equal(tags(), "v1.2.3");
  // 模拟接口没有名单数据，查询必然失败：要提示，但不拦发版
  assert.match(tagged.out, /查询失败[\s\S]*does not block the release[\s\S]*Creating and pushing tag/);
  const again = await release(ready);
  assert.notEqual(again.status, 0);
  assert.match(again.out, /already exists/);

  git("tag", "-d", "v1.2.3");
  spawnSync("git", ["tag", "-d", "v1.2.3"], { cwd: origin });
  const fromSource = await release(pending, "-AllowSourceBuild");
  assert.equal(fromSource.status, 0, fromSource.out);
  assert.equal(tags(), "v1.2.3");
});

