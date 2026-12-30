// 发布脚本的行为测试：git 是真的（远端为临时裸仓库），gh 是带状态的替身，不访问网络。
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { assertLocalAssets, compareVersions, knownAssets } from "../publish-release.mjs";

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
const save = () => fs.writeFileSync(file, JSON.stringify(state));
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
  byId.body = fs.readFileSync(flag("body").slice(1), "utf8");
  if (flag("make_latest") === "true") state.latest = byId.id;
  else if (state.latest === byId.id) state.latest = null;
  reply(view(byId));
}
if (url.startsWith("?")) reply([state.releases.map(view)]);
const found = url === "/latest" ? state.releases.find((r) => r.id === state.latest)
  : url.startsWith("/tags/") ? state.releases.find((r) => !r.draft && "/tags/" + r.tag_name === url) : byId;
if (!found) die("Not Found (HTTP 404)");
reply(view(found));
`;

/** 替身清单记录每个文件的内容，用来判断远端清单是否与远端文件对得上。 */
const manifestOf = (names, content) => JSON.stringify(Object.fromEntries(names.filter((name) => name !== "SHA256SUMS.txt").map((name) => [name, content(name)])));

function release(id, tag, names, over = {}) {
  const old = (name) => `old ${name}`;
  return {
    id, tag_name: tag, draft: false, body: "old notes", ...over,
    assets: names.map((name, i) => {
      const content = name === "latest.json" ? manifestOf(names.filter((n) => n !== "latest.json"), old) : old(name);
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
  const fresh = (name) => `new ${name}`;
  for (const name of files) {
    writeFileSync(join(work, "dist", name), name === "latest.json" ? manifestOf(files.filter((n) => n !== "latest.json"), fresh) : fresh(name));
  }
  writeFileSync(join(work, "notes.md"), "new notes");
  writeFileSync(env.FAKE_GH_STATE, JSON.stringify({ releases: [], latest: null, nextId: 9000, writes: 0, log: [], ...state }));
  return { root, work, origin, commit, other, env, git, files, read: () => JSON.parse(readFileSync(env.FAKE_GH_STATE, "utf8")) };
}

function runPublish(ctx, { sidecar = false } = {}) {
  return spawnSync(process.execPath, [SCRIPT, "publish", "--repo", REPO, "--tag", TAG, "--version", VERSION, "--commit", ctx.commit,
    "--sidecar-ready", String(sidecar), "--dir", "dist", "--notes", "notes.md"], { cwd: ctx.work, env: ctx.env, encoding: "utf8" });
}

const current = (state) => state.releases.find((r) => r.tag_name === TAG);
const names = (r) => r.assets.map((asset) => asset.name).sort();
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

test("上传期间标签被移动：新 Release 停在草稿，不公开", POSIX_ONLY, (t) => {
  const ctx = setup(t);
  const state = ctx.read();
  state.moveTag = { dir: ctx.origin, ref: `refs/tags/${TAG}`, to: ctx.other };
  writeFileSync(ctx.env.FAKE_GH_STATE, JSON.stringify(state));
  const stopped = runPublish(ctx);
  assert.equal(stopped.status, 1);
  assert.match(stopped.stderr, /正在发布的是/);
  assert.equal(current(ctx.read()).draft, true);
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

test("重发在任一写操作中断：公开的更新清单要么没有，要么与远端文件完全对应；重跑可收敛", POSIX_ONLY, (t) => {
  const full = [...BASE, ...SIDECAR, "latest.json"];
  let interrupted = 0;
  for (let failAt = 1; ; failAt += 1) {
    const ctx = setup(t, { releases: [release(5, TAG, full)], latest: 5, failAt });
    const first = runPublish(ctx);
    const remote = current(ctx.read());
    const content = new Map(remote.assets.map((asset) => [asset.name, asset.content]));
    for (const [name, expected] of Object.entries(JSON.parse(content.get("latest.json") ?? "{}"))) {
      assert.equal(content.get(name), expected, `第 ${failAt} 个写操作失败后，清单指向的 ${name} 对不上`);
    }
    if (first.status === 0) break;
    interrupted += 1;
    assert.match(first.stderr, /HTTP 502/);
    assert.equal(runPublish(ctx).status, 0);
    assert.deepEqual(names(current(ctx.read())), [...ctx.files].sort());
  }
  assert.ok(interrupted >= 6, `应覆盖删除、上传与更新各步，实际 ${interrupted}`);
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
    for (const match of ["releases/tags/", "releases\\?per_page", "releases/latest"]) {
      const ctx = setup(t, { fail: { match, message } });
      const stopped = runPublish(ctx);
      assert.equal(stopped.status, 1, `${match} ${message}`);
      assert.ok(stopped.stderr.includes(message), stopped.stderr);
      assert.deepEqual(ctx.read().log.filter(isWrite), []);
    }
  }
});

test("latest：补发旧版本不抢占，更新已有 Release 不改变原状态", POSIX_ONLY, (t) => {
  const cases = [
    ["补发比 latest 旧的版本", { releases: [release(1, "v1.10.0", ["a"])], latest: 1 }, 1],
    ["重发较旧的已有 Release", { releases: [release(1, "v1.10.0", ["a"]), release(5, TAG, BASE)], latest: 1 }, 1],
    ["重发正是 latest 的 Release", { releases: [release(5, TAG, BASE)], latest: 5 }, 5],
    ["人工把 latest 指向更旧版本后重发", { releases: [release(1, "v1.2.2", ["a"]), release(5, TAG, BASE)], latest: 1 }, 1],
  ];
  for (const [label, state, latest] of cases) {
    const ctx = setup(t, state);
    const done = runPublish(ctx);
    assert.equal(done.status, 0, done.stderr);
    assert.equal(ctx.read().latest, latest, label);
    assert.equal(current(ctx.read()).draft, false, label);
  }
});

test("版本比较与本地待发布目录核对", () => {
  const ordered = ["0.9.9", "1.0.0-rc.2", "1.0.0-rc.10", "1.0.0", "1.0.10", "1.2.0"];
  for (let i = 1; i < ordered.length; i += 1) {
    assert.ok(compareVersions(ordered[i], ordered[i - 1]) > 0, ordered[i]);
    assert.ok(compareVersions(ordered[i - 1], ordered[i]) < 0, ordered[i]);
  }
  assert.equal(compareVersions("1.0.0", "1.0.0"), 0);
  assert.throws(() => compareVersions("1.0.0", "nightly"), /无法比较/);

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
