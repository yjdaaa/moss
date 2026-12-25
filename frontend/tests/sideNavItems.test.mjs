// 新外壳五页签与「设备」页入口可见性（摄像头在桌面端与本机安全浏览器可见，小智仅桌面端可见）。
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import test from "node:test";
import assert from "node:assert/strict";
import { ssrLoadModule } from "./_viteSsr.mjs";

test("新外壳五页签固定为首页/画板/材料/设备/设置，设备页按环境裁剪小智与摄像头入口", async () => {
  const { TABS, resolveRoute } = await ssrLoadModule("/src/app/routes.js");
  const { DeviceHome } = await ssrLoadModule("/src/features/device/DeviceHome.jsx");

  assert.deepEqual(
    TABS.map((t) => [t.label, t.path]),
    [
      ["首页", "/"],
      ["画板", "/draw"],
      ["材料", "/material-lab"],
      ["设备", "/device"],
      ["设置", "/settings"],
    ],
  );

  // 远程 / 不支持摄像头的网页端：隐藏小智与摄像头
  const remoteHtml = renderToStaticMarkup(
    React.createElement(DeviceHome, {
      connectionStatus: { connected: false },
      voiceEnabled: false,
      cameraEnabled: false,
    }),
  );
  assert.match(remoteHtml, /device-entry-laser/);
  assert.match(remoteHtml, /device-entry-twin/);
  assert.doesNotMatch(remoteHtml, /device-entry-voice/);
  assert.doesNotMatch(remoteHtml, /device-entry-camera/);

  // 本机安全浏览器支持 USB 摄像头：显示摄像头，隐藏小智
  const webCamHtml = renderToStaticMarkup(
    React.createElement(DeviceHome, {
      connectionStatus: { connected: false },
      voiceEnabled: false,
      cameraEnabled: true,
    }),
  );
  assert.match(webCamHtml, /device-entry-camera/);
  assert.doesNotMatch(webCamHtml, /device-entry-voice/);

  // 桌面端：显示小智与摄像头
  const desktopHtml = renderToStaticMarkup(
    React.createElement(DeviceHome, {
      connectionStatus: { connected: true },
      voiceEnabled: true,
      cameraEnabled: true,
    }),
  );
  assert.match(desktopHtml, /device-entry-voice/);
  assert.match(desktopHtml, /device-entry-camera/);

  // 路由同样执行权限裁剪
  assert.equal(resolveRoute("/device/voice", { voiceEnabled: false, cameraEnabled: false }).redirect, "/");
  assert.equal(resolveRoute("/device/camera", { voiceEnabled: false, cameraEnabled: true }).page, "device-camera");
  assert.equal(resolveRoute("/ai", { voiceEnabled: false, cameraEnabled: false }).redirect, "/settings/advanced");
});
