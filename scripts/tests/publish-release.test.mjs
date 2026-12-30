// 发布脚本的行为测试：git 是真的（远端为临时裸仓库），gh 是带状态的替身，不访问网络。
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { assertLocalAssets, knownAssets, shouldBeLatest } from "../publish-release.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const SCRIPT = join(ROOT, "scripts/publish-release.mjs");
const REPO = "owner/moss";
const VERSION = "1.2.3";
const TAG = `v${VERSION}`;
const POSIX_ONLY = { skip: process.platform === "win32" };

const LITE = `MOSS_${VERSION}_x64-lite-setup.exe`;
const APK = `MOSS_${VERSION}_android_aarch64.apk`;
const BASE = [LITE, APK, `MOSS_${VERSION}_windows_x64_portable.exe`, `MOSS_${VERSION}_macos_universal.dmg`, "SHA256SUMS.txt"];
const UPDATER = `MOSS_${VERSION}_macos_universal.app.tar.gz`;
const SIDECAR = [`MOSS_${VERSION}_x64-offline-voice-setup.exe`, `moss-voice-local-${VERSION}-gpl-source.zip`, UPDATER];

// 只实现发布脚本用到的接口。fail 让匹配的调用报错；failAt 让第 N 个写操作报错。
const FAKE_GH = String.raw`#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const file = process.env.FAKE_GH_STATE;
const state = JSON.parse(fs.readFileSync(file, "utf8"));
const args = process.argv.slice(2);
const line = args.join(" ");
const save = () => {
  // 记下公开过的内容，用来断言错误的包从未对外可见
  for (const r of state.releases) if (!r.draft) for (const asset of r.assets) if (!state.publicSeen.includes(asset.content)) state.publicSeen.push(asset.content);
  fs.writeFileSync(file, JSON.stringify(state));
};
const fallbackLatest = () => { state.latest = state.releases.filter((r) => !r.draft).at(-1)?.id ?? null; };
const die = (message) => { save(); process.stderr.write("gh: " + message + "\n"); process.exit(1); };
const reply = (value) => { save(); process.stdout.write(JSON.stringify(value)); process.exit(0); };
state.log.push(line);
if (state.fail && new RegExp(state.fail.match).test(line)) die(state.fail.message);
if (/^release (upload|create|edit)|-X /.test(line) && ++state.writes === state.failAt) die("Server Error (HTTP 502)");
const view = (r) => ({ ...r, assets: r.assets.map(({ content, ...asset }) => asset) });
const flag = (name) => { const hit = args.find((arg) => arg.startsWith(name + "=")); return hit && hit.slice(name.length + 1); };
if (args[0] === "release" && args[1] === "upload") {
  const release = state.releases.find((r) => r.tag_name === args[2]);
  for (const spec of args.filter((arg) => arg.includes("#"))) {
    const [from, label] = spec.split("#");
    const content = fs.readFileSync(from, "utf8");
    release.assets = release.assets.filter((asset) => asset.name !== path.basename(from));
    release.assets.push({ id: ++state.nextId, name: path.basename(from), size: Buffer.byteLength(content), label, content });
  }
  if (state.moveTag) require("node:child_process").execFileSync("git", ["-C", state.moveTag.dir, "update-ref", state.moveTag.ref, state.moveTag.to]);
  if (state.publishDuringUpload) { state.releases.push(state.publishDuringUpload); state.latest = state.publishDuringUpload.id; }
  reply(null);
}
if (args[0] !== "api") die("unsupported " + line);
const url = args[1].replace("repos/owner/moss/releases", "");
const method = args.includes("-X") ? args[args.indexOf("-X") + 1] : "GET";
const byId = state.releases.find((r) => "/" + r.id === url);
if (method === "POST" && url === "") {
  const release = { id: ++state.nextId, tag_name: flag("tag_name"), draft: flag("draft") === "true", assets: [] };
  state.releases.push(release);
  reply(view(release));
}
if (method === "DELETE") {
  for (const r of state.releases) r.assets = r.assets.filter((asset) => "/assets/" + asset.id !== url);
  save(); process.exit(0);
}
if (method === "PATCH" && byId) {
  byId.draft = flag("draft") === "true";
  if (flag("body")) byId.body = fs.readFileSync(flag("body").slice(1), "utf8");
  if (flag("make_latest") === "true") state.latest = byId.id;
  else if (state.latest === byId.id) fallbackLatest();
  reply(view(byId));
}
if (url.startsWith("?")) reply([state.releases.map(view)]);
const found = url === "/latest" ? state.releases.find((r) => r.id === state.latest)
  : url.startsWith("/tags/") ? state.releases.find((r) => !r.draft && "/tags/" + r.tag_name === url) : byId;
if (!found) die("Not Found (HTTP 404)");
reply(view(found));
`;

function release(id, tag, names, over = {}) {
  return {
    id, tag_name: tag, draft: false, body: "old notes", ...over,
    assets: names.map((name, i) => {
      const content = `old ${name}`;
      return { id: id * 100 + i, name, size: Buffer.byteLength(content), content };
    }),
  };
}

function setup(t, { files = [...BASE, "latest.json"], annotated = true, ...state } = {}) {
  const root = mkdtempSync(join(tmpdir(), "moss-publish-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = {
    PATH: `${join(root, "bin")}${delimiter}${process.env.PATH}`, HOME: root,
    GIT_CONFIG_GLOBAL: join(root, "no-gitconfig"), GIT_CONFIG_NOSYSTEM: "1", GIT_TERMINAL_PROMPT: "0",
    GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@example.invalid", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@example.invalid",
    FAKE_GH_STATE: join(root, "state.json"),
  };
  const work = join(root, "work");
  const origin = join(root, "origin.git");
  for (const dir of ["bin", "work", "work/dist"]) mkdirSync(join(root, dir));
  const git = (...args) => {
    const result = spawnSync("git", args, { cwd: work, env, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git("init", "-q", "--bare", origin);
  git("init", "-q", "-b", "main");
  git("remote", "add", "origin", origin);
  git("commit", "-q", "--allow-empty", "-m", "release");
  const commit = git("rev-parse", "HEAD");
  git("tag", ...(annotated ? ["-a", "-m", TAG] : []), TAG);
  git("commit", "-q", "--allow-empty", "-m", "other");
  const other = git("rev-parse", "HEAD");
  git("push", "-q", "origin", "main", TAG);

  writeFileSync(join(root, "bin/gh"), FAKE_GH, { mode: 0o755 });
  for (const name of files) writeFileSync(join(work, "dist", name), `new ${name}`);
  writeFileSync(join(work, "notes.md"), "new notes");
  writeFileSync(env.FAKE_GH_STATE, JSON.stringify({ releases: [], latest: null, nextId: 9000, writes: 0, log: [], publicSeen: [], ...state }));
  const read = () => JSON.parse(readFileSync(env.FAKE_GH_STATE, "utf8"));
  const patch = (over) => writeFileSync(env.FAKE_GH_STATE, JSON.stringify({ ...read(), ...over }));
  return { root, work, origin, commit, other, env, git, files, read, patch };
}

function runPublish(ctx, { sidecar = false, version = VERSION } = {}) {
  return spawnSync(process.execPath, [SCRIPT, "publish", "--repo", REPO, "--tag", `v${version}`, "--version", version, "--commit", ctx.commit,
    "--sidecar-ready", String(sidecar), "--dir", "dist", "--notes", "notes.md"], { cwd: ctx.work, env: ctx.env, encoding: "utf8" });
}

const current = (state) => state.releases.find((r) => r.tag_name === TAG);
const names = (r) => r.assets.map((asset) => asset.name).sort();
const newInPublic = (state) => state.publicSeen.filter((content) => content.startsWith("new "));
const isWrite = (line) => /^release |-X /.test(line);

test("新标签：附注标签解到提交后发布，资产齐全才公开，并成为 latest", POSIX_ONLY, (t) => {
  for (const annotated of [true, false]) {
    const ctx = setup(t, { annotated, releases: [release(1, "v1.2.2", ["a"])], latest: 1 });
    const done = runPublish(ctx);
    assert.equal(done.status, 0, done.stderr);
    const state = ctx.read();
    assert.deepEqual(names(current(state)), [...ctx.files].sort());
    assert.equal(current(state).draft, false);
    assert.equal(current(state).body, "new notes");
    assert.equal(state.latest, current(state).id);
    assert.equal(current(state).assets.find((asset) => asset.name === LITE).label, "Windows 轻量版安装包");
    assert.match(state.log.at(-1), /-X PATCH .*draft=false/, "公开是最后一步");
  }
});

test("远端标签被移动、删除或读不到时，签名前核对与发布都停止且不写远端", POSIX_ONLY, (t) => {
  const checkTag = (ctx) => spawnSync(process.execPath, [SCRIPT, "check-tag", "--tag", TAG, "--commit", ctx.commit], { cwd: ctx.work, env: ctx.env, encoding: "utf8" });
  assert.equal(checkTag(setup(t)).status, 0);
  const cases = [
    [(ctx) => ctx.git("push", "-q", "-f", "origin", `${ctx.other}:refs/tags/${TAG}`), /指向 [0-9a-f]{40}，正在发布的是/],
    [(ctx) => ctx.git("push", "-q", "origin", `:refs/tags/${TAG}`), /标签已不存在/],
    [(ctx) => ctx.git("remote", "set-url", "origin", join(ctx.root, "missing.git")), /读取远端标签失败/],
  ];
  for (const [change, reason] of cases) {
    const ctx = setup(t);
    change(ctx);
    for (const result of [checkTag(ctx), runPublish(ctx)]) {
      assert.equal(result.status, 1);
      assert.match(result.stderr, reason);
    }
    assert.deepEqual(ctx.read().log.filter(isWrite), []);
  }
});

test("上传期间标签被移动：新建和重发都停在草稿，本次的包从未公开过", POSIX_ONLY, (t) => {
  for (const state of [{}, { releases: [release(5, TAG, [...BASE, "latest.json"])], latest: 5 }]) {
    const ctx = setup(t, state);
    ctx.patch({ moveTag: { dir: ctx.origin, ref: `refs/tags/${TAG}`, to: ctx.other } });
    const stopped = runPublish(ctx);
    assert.equal(stopped.status, 1);
    assert.match(stopped.stderr, /正在发布的是/);
    assert.equal(current(ctx.read()).draft, true);
    assert.deepEqual(newInPublic(ctx.read()), []);
  }
});

test("重发：离线语音、对应源码、更新包和更新清单的旧资产按本次结果清掉", POSIX_ONLY, (t) => {
  const full = [...BASE, ...SIDECAR, "latest.json"];
  const cases = [
    [{ files: [...BASE, "latest.json"] }, false],
    [{ files: BASE }, false],
    [{ files: [...BASE, ...SIDECAR.slice(0, 2)] }, true],
    [{ files: full }, true],
  ];
  for (const [options, sidecar] of cases) {
    const ctx = setup(t, { ...options, releases: [release(5, TAG, full)], latest: 5 });
    const done = runPublish(ctx, { sidecar });
    assert.equal(done.status, 0, done.stderr);
    const after = current(ctx.read());
    assert.deepEqual(names(after), [...options.files].sort());
    assert.ok(after.assets.every((asset) => !asset.content.includes("old ")), "不得残留旧内容");
    assert.equal(after.body, "new notes");
  }
});

test("重发时远端有不认识的资产：报错点名，不删除也不改动任何东西", POSIX_ONLY, (t) => {
  const before = release(5, TAG, [...BASE, "latest.json", "manual-hotfix.zip"]);
  const ctx = setup(t, { releases: [before], latest: 5 });
  const stopped = runPublish(ctx);
  assert.equal(stopped.status, 1);
  assert.match(stopped.stderr, /不认识的资产：manual-hotfix\.zip/);
  assert.deepEqual(ctx.read().log.filter(isWrite), []);
  assert.deepEqual(current(ctx.read()), before);
});

test("重发在任一步失败：转草稿前远端原样不动，之后停在草稿；重跑恢复公开与 latest", POSIX_ONLY, (t) => {
  const full = [...BASE, ...SIDECAR, "latest.json"];
  const before = release(5, TAG, full);
  const attempt = (failure) => {
    const ctx = setup(t, { releases: [before], latest: 5, ...failure });
    const first = runPublish(ctx);
    if (first.status === 0) return { done: true };
    const failed = ctx.read();
    assert.deepEqual(newInPublic(failed), []);
    ctx.patch({ fail: null, failAt: null });
    const second = runPublish(ctx);
    assert.equal(second.status, 0, second.stderr);
    const state = ctx.read();
    assert.equal(state.releases.length, 1);
    assert.deepEqual([current(state).draft, state.latest, names(current(state))], [false, 5, [...ctx.files].sort()]);
    return { release: current(failed) };
  };
  // 写操作依次是：转草稿、删除 3 个旧资产、上传、公开
  assert.deepEqual(attempt({ failAt: 1 }).release, before);
  for (let failAt = 2; failAt <= 6; failAt += 1) assert.equal(attempt({ failAt }).release.draft, true, `第 ${failAt} 个写操作`);
  assert.equal(attempt({ failAt: 7 }).done, true);
  for (const match of ["releases/5$", "releases/latest"]) {
    assert.equal(attempt({ fail: { match, message: "Bad Gateway (HTTP 502)" } }).release.draft, true, match);
  }
});

test("新发布中断后留下的草稿会接着用，不会再建一个；多个草稿交给人处理", POSIX_ONLY, (t) => {
  const ctx = setup(t, { failAt: 2 });
  assert.equal(runPublish(ctx).status, 1);
  assert.equal(current(ctx.read()).draft, true);
  assert.equal(runPublish(ctx).status, 0);
  assert.equal(ctx.read().releases.length, 1);
  assert.equal(current(ctx.read()).draft, false);

  const twins = setup(t, { releases: [release(5, TAG, [], { draft: true }), release(6, TAG, [], { draft: true })] });
  const stopped = runPublish(twins);
  assert.equal(stopped.status, 1);
  assert.match(stopped.stderr, /有 2 个草稿/);
});

test("查询 Release 只有 404 才新建，鉴权、限流、服务端和网络错误都停止", POSIX_ONLY, (t) => {
  for (const message of ["Bad credentials (HTTP 401)", "API rate limit exceeded (HTTP 403)", "Bad Gateway (HTTP 502)", "error connecting to api.github.com"]) {
    for (const match of ["releases/tags/", "releases\\?per_page"]) {
      const ctx = setup(t, { fail: { match, message } });
      const stopped = runPublish(ctx);
      assert.equal(stopped.status, 1, `${match} ${message}`);
      assert.ok(stopped.stderr.includes(message), stopped.stderr);
      assert.deepEqual(ctx.read().log.filter(isWrite), []);
    }
  }
});

test("latest：补发或重发旧版本不抢占，重发最新版仍是 latest", POSIX_ONLY, (t) => {
  const cases = [
    ["补发比 latest 旧的版本", { releases: [release(1, "v1.10.0", ["a"])], latest: 1 }, 1],
    ["重发较旧的已有 Release", { releases: [release(1, "v1.10.0", ["a"]), release(5, TAG, BASE)], latest: 1 }, 1],
    ["重发当前最新版", { releases: [release(1, "v1.2.2", ["a"]), release(5, TAG, BASE)], latest: 5 }, 5],
    ["重发唯一的版本", { releases: [release(5, TAG, BASE)], latest: 5 }, 5],
  ];
  for (const [label, state, latest] of cases) {
    const ctx = setup(t, state);
    const done = runPublish(ctx);
    assert.equal(done.status, 0, done.stderr);
    assert.equal(ctx.read().latest, latest, label);
    assert.equal(current(ctx.read()).draft, false, label);
  }
});

test("latest：上传期间更新的版本先发布，后完成的旧版本不会抢回去", POSIX_ONLY, (t) => {
  for (const state of [{ releases: [release(1, "v1.2.2", ["a"])], latest: 1 }, { releases: [release(5, TAG, BASE)], latest: 5 }]) {
    const ctx = setup(t, { ...state, publishDuringUpload: release(8, "v1.3.0", ["b"]) });
    const done = runPublish(ctx);
    assert.equal(done.status, 0, done.stderr);
    assert.equal(ctx.read().latest, 8);
    assert.equal(current(ctx.read()).draft, false);
  }
});

test("latest 的标签名不是 vX.Y.Z 时报错并停在草稿", POSIX_ONLY, (t) => {
  const ctx = setup(t, { releases: [release(1, "nightly", ["a"])], latest: 1 });
  const stopped = runPublish(ctx);
  assert.equal(stopped.status, 1);
  assert.match(stopped.stderr, /当前 latest 的标签 nightly 不是 vX\.Y\.Z/);
  assert.deepEqual([current(ctx.read()).draft, ctx.read().latest], [true, 1]);
});

test("预发布版本能发布，但不标为 latest", POSIX_ONLY, (t) => {
  for (const state of [{}, { releases: [release(1, "v1.2.2", ["a"])], latest: 1 }]) {
    const version = "1.3.0-rc.1";
    const ctx = setup(t, { files: BASE.map((name) => name.replace(VERSION, version)), ...state });
    ctx.git("push", "-q", "origin", `${ctx.commit}:refs/tags/v${version}`);
    const done = runPublish(ctx, { version });
    assert.equal(done.status, 0, done.stderr);
    assert.equal(ctx.read().latest, state.latest ?? null);
    assert.equal(ctx.read().releases.at(-1).draft, false);
  }
});

test("版本比较与本地待发布目录核对", () => {
  for (const [version, latest, expected] of [
    ["1.2.3", undefined, true], ["1.2.3", "v1.2.2", true], ["1.10.0", "v1.9.9", true], ["2.0.0", "v1.99.99", true],
    ["1.2.3", "v1.2.3", false], ["1.9.9", "v1.10.0", false], ["1.2.3", "v2.0.0", false],
    ["2.0.0-rc.1", "v1.0.0", false], ["2.0.0-rc.1", undefined, false], ["2.0.0.1", "v1.0.0", false],
  ]) assert.equal(shouldBeLatest(version, latest), expected, `${version} ${latest}`);
  assert.throws(() => shouldBeLatest("1.0.0", "v1.0.0-rc.1"), /不是 vX\.Y\.Z/);

  assert.equal(knownAssets(VERSION, true).size, 9);
  assertLocalAssets(BASE, VERSION, false);
  assertLocalAssets([...BASE, ...SIDECAR, "latest.json"], VERSION, true);
  for (const [files, sidecar] of [
    [BASE.slice(1), false], [[...BASE, SIDECAR[0]], false], [[...BASE, UPDATER], false], [BASE, true],
    [[...BASE, `MOSS_${VERSION}_android_aarch64-unsigned.apk`], false], [[...BASE, `${APK}.sig`], false],
  ]) {
    assert.throws(() => assertLocalAssets(files, VERSION, sidecar), /待发布文件不符/);
  }
});
