import test from "node:test";
import assert from "node:assert/strict";
import { findLinkCapacity, linkCapacityText, linkCheckBody, linkCheckTarget } from "../src/linkCheck.js";

test("机器体检（r108）：机器标识与后端 describe 同格式，请求体带确认与连接字段", () => {
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: " 192.168.1.10 ", network_telnet_port: 23 }), "192.168.1.10:23");
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: "[fe80::1]", network_telnet_port: 23 }), "[fe80::1]:23");
  assert.equal(linkCheckTarget({ connection_mode: "serial", port: "COM3", baudrate: 115200 }), "COM3@115200");
  assert.equal(linkCheckTarget({ connection_mode: "network", network_host: "", network_telnet_port: 23 }), "");
  assert.equal(linkCheckTarget({ connection_mode: "serial", port: "", baudrate: 115200 }), "");
  assert.deepEqual(linkCheckBody({ connection_mode: "serial", port: " COM3 ", baudrate: 115200, network_host: "x" }), {
    confirmed: true, connection_mode: "serial", port: "COM3", baudrate: 115200,
  });
  assert.deepEqual(linkCheckBody({ connection_mode: "network", network_host: "10.0.0.5", network_telnet_port: 23, port: "COM3" }), {
    confirmed: true, connection_mode: "network", network_host: "10.0.0.5", network_telnet_port: 23,
  });
});

test("机器体检（r108）：按机器找记录，结果说明写清每秒行数、照片建议速度与串口限制", () => {
  const status = { targets: [{ target: "10.0.0.5:23", lines_per_sec: 812.4, photo_feed_hint_mm_per_min: 4140 }] };
  assert.equal(findLinkCapacity(status, "10.0.0.5:23").lines_per_sec, 812.4);
  assert.equal(findLinkCapacity(status, "10.0.0.6:23"), null);
  assert.equal(findLinkCapacity(null, "10.0.0.5:23"), null);
  assert.equal(linkCapacityText(status.targets[0]), "每秒约能送 812 行 · 照片（0.1 mm 行距）建议不超过 4140 mm/min");
  assert.equal(
    linkCapacityText({ lines_per_sec: 720, measured_lines_per_sec: 1500, serial_lines_limit: 720, photo_feed_hint_mm_per_min: 3670 }),
    "每秒约能送 720 行 · 照片（0.1 mm 行距）建议不超过 3670 mm/min · 受串口波特率限制",
  );
  assert.equal(linkCapacityText(null), null);
  assert.equal(linkCapacityText({ lines_per_sec: 0 }), null);
});
