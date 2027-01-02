import assert from "node:assert/strict";
import test from "node:test";
import { voiceParentSection, voicePathFor } from "../src/features/voice/voiceRoutes.js";
import { resolveRoute } from "../src/app/routes.js";

test("旧入口逐一落到对应的小智页，模型项带原锚点，手机网页不开放", () => {
  const cases = [
    ["builtin-service", "help", "voice-builtin-start"],
    ["settings-builtinAdvanced", "adv", "voice-builtin-mqtt-enabled"],
    ["official-jev", "model/more"], ["builtin-model-jev", "model/more"],
    ["vision", "model/vis"], ["managed-clone", "clone"],
    ["local-models", "dl", "voice-local-row-small"],
    ["local-models", "model/vad", "voice-local-vad-addons"],
    ["local-models", "model/more", "voice-local-colab-bridge"],
    ["experience", "words", "voice-experience-accuracy"],
    ["builtin-devices", "hw"], ["device-usb-provision", "usb"],
    ["screen-preview", "face"], ["live-debug-traces", "chat"],
    ["home-approvals", "home"], ["memory", "priv"],
  ];
  for (const kind of ["asr", "llm", "tts"]) {
    cases.push([`builtin-model-${kind}`, `model/${kind}`], ["", `model/${kind}`, `voice-builtin-mix-select-${kind}`]);
  }
  for (const [group, subpath, target] of cases) {
    const { path, anchor } = voicePathFor({ group, target });
    assert.equal(path, `/device/voice/${subpath}`);
    if (target) assert.equal(anchor, target);
    assert.equal(resolveRoute(path).redirect, "/");
    assert.equal(resolveRoute(path, { voiceEnabled: true }).params.subpath, subpath);
  }
  assert.deepEqual(voicePathFor({ group: "ai-bench-hub", target: "voice-debug-inject-switch" }),
    { path: "/settings/advanced", anchor: "voice-debug-inject-switch" });
});

test("小智返回上一层只认 voiceParentSection", () => {
  assert.equal(voiceParentSection("who"), "priv");
  for (const section of ["music", "docs", "web", "home"]) {
    assert.equal(voiceParentSection(section), "more", section);
  }
  assert.equal(voiceParentSection("home/connect"), null);
  assert.equal(voiceParentSection("tools"), null);
  assert.equal(voiceParentSection("tools/strict"), "");
  assert.equal(voiceParentSection("tools/strict", { voiceMode: "builtin" }), "");
  assert.equal(voiceParentSection("model/asr", { voiceMode: "official", isModel: true }), "");
  assert.equal(voiceParentSection("model/more", { voiceMode: "official", isModel: true }), "");
  assert.equal(voiceParentSection("model/asr", { voiceMode: "builtin", isModel: true }), null);
  assert.equal(voiceParentSection("model", { voiceMode: "official", isModel: false }), null);
});
