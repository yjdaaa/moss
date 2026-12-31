// Actual React VoiceHomeCard with a fake native bridge. No Home Assistant, token or device is touched.
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from 'node:assert/strict';
import { openTestPage, registerFixtureMount } from './_harness.mjs';

const TOKEN = 'fake-long-lived-token-for-ui-test-0001';
const { fixtureUrl, page, close } = await openTestPage({ contextOptions: { hasTouch: true }, viewport: { width: 1100, height: 900 } });
try {
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('dialog', (dialog) => dialog.accept());
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const { default: Card } = await import('/src/features/voice/VoiceHomeCard.jsx');
    const { AppDialogHost } = await import('/src/ui/AppDialog.jsx');
    const { installPhoneLayout } = await import('/src/shared/lib/phoneLayout.js');
    installPhoneLayout();
    const root = createRoot(rootEl);
    rootEl.className = "m-ui";
    window.renderHome = (section) => root.render(React.createElement(React.Fragment, null,
      React.createElement(Card, { section }), React.createElement(AppDialogHost)));
    window.renderHome();
  });
  await page.addInitScript(() => {
    window.__calls = [];
    let policy = 1, credential = 1, configured = false;
    let settings = { enabled: false, base_url: '', entities: [] };
    const status = () => ({ revision: policy, credential_revision: credential, settings, key_configured: configured, voice_read_enabled: false, voice_control_enabled: false, recovery_only: false });
    function assertRevision(input) {
      if (input.expected_revision !== policy || (!input.settings && input.expected_credential_revision !== credential)) throw Error("expired");
    }
    window.__failList = false;
    window.__TAURI__ = { core: { invoke: async (command, args = {}) => {
      const input = args.input;
      window.__calls.push({ command, input: input === undefined ? undefined : JSON.parse(JSON.stringify(input)) });
      if (command === 'voice_home_status') return status();
      if (command === 'voice_home_approvals') return { can_control: false, approvals: [{
        approval_id: 'desk-action', entity_id: 'light.desk', service: 'light.turn_on', status: 'pending',
        summary: '家居动作 /api/services/light/turn_on → light.desk，等待电脑批准',
        parameters: { brightness: 80, transition: 0, extra: { mode: 'eco' } }, digest: 'desk-digest', can_approve: false,
        device_suffix: 'desk', expires_at: 1790000000,
      }, {
        approval_id: 'missing-device', entity_id: 'climate.unknown', service: 'climate.set_temperature', status: 'pending',
        summary: '家居动作 /api/services/climate/set_temperature → climate.unknown，等待电脑批准',
        parameters: { temperature: 26, fan_speed: 'low' }, digest: 'climate-digest', can_approve: false,
        device_suffix: 'room', expires_at: 1790000000,
      }, {
        approval_id: 'unknown-action', entity_id: 'light.desk', service: 'light.custom_scene', status: 'pending',
        summary: '切换书桌灯场景', parameters: {}, digest: 'scene-digest', can_approve: false,
        device_suffix: 'desk', expires_at: 1790000000,
      }] };
      if (command === 'voice_home_token_save') { credential += 1; configured = input.action === 'set'; return { credential_revision: credential, key_configured: configured }; }
      if (command === 'voice_home_save') { assertRevision(input);
        policy += 1;
        if (input.settings) settings = input.settings;
        else for (const item of settings.entities) {
          if (!input.entity_ids.includes(item.entity_id)) continue;
          item.policy = input.policy;
          if (input.confirmed) item.direct_confirmed = true;
        }
        return status(); }
      if (command === 'voice_home_discover') {
        if (input?.scope !== 'entities') throw Error('whitelist discover not expected here');
        if (window.__failList) throw { message: 'Home Assistant 拒绝访问，请检查令牌', code: 'home_unauthorized' };
        return { policy_revision: policy, credential_revision: credential, entities: [
          { entity_id: 'light.desk', name: '书桌灯', domain: 'light' },
          { entity_id: 'light.hall', name: '玄关灯', domain: 'light' },
          { entity_id: 'lock.front', name: '前门锁', domain: 'lock' },
          { entity_id: 'switch.fan', name: '', domain: 'switch' },
        ] };
      }
      throw Error('Unexpected command ' + command);
    } } };
  });
  await page.goto(fixtureUrl);
  await page.locator('#voice-home-connection-state').waitFor();
  await page.locator('#voice-home-connect').waitFor();
  await page.waitForFunction(() => window.__calls.some((c) => c.command === 'voice_home_status'));

  // 读设备列表只在点击时发生：加载、输入期间都不会调用
  assert.equal(await page.evaluate(() => window.__calls.filter((c) => c.command === 'voice_home_discover').length), 0, '页面加载不读设备列表');
  await page.locator('#voice-home-picker-hint').waitFor({ state: 'attached' });

  // 没填地址 / 令牌时不发任何请求，并说清缺什么
  await page.locator('#voice-home-connect').click();
  await page.getByRole('alert').filter({ hasText: '请先填写 Home Assistant 的 HTTPS 地址' }).waitFor();
  await page.getByPlaceholder('https://ha.example.test:8123/').fill('https://ha.example.test:8123/');
  await page.locator('#voice-home-connect').click();
  await page.getByRole('alert').filter({ hasText: '请先填写长期访问令牌' }).waitFor();
  assert.equal(await page.evaluate(() => window.__calls.filter((c) => c.command !== 'voice_home_status').length), 0, '校验不过不调用后端');

  // 地址写错（http://、带子路径）时先在页面拦下：令牌不写、不调后端，旧授权不丢
  await page.getByPlaceholder('粘贴长期访问令牌').fill(TOKEN);
  for (const [bad, reason] of [['http://ha.example.test:8123/', '必须以 https:// 开头'], ['https://ha.example.test:8123/api', '不能带子路径']]) {
    await page.getByPlaceholder('https://ha.example.test:8123/').fill(bad);
    await page.locator('#voice-home-connect').click();
    await page.getByRole('alert').filter({ hasText: reason }).waitFor();
  }
  assert.equal(await page.evaluate(() => window.__calls.filter((c) => c.command !== 'voice_home_status').length), 0, '地址不合法时不写令牌也不调后端');
  await page.getByPlaceholder('https://ha.example.test:8123/').fill('https://ha.example.test:8123/');

  // 读取失败：错误显示出来，不显示列表
  await page.evaluate(() => { window.__failList = true; });
  await page.getByPlaceholder('粘贴长期访问令牌').fill(TOKEN);
  await page.locator('#voice-home-connect').click();
  await page.getByRole('alert').filter({ hasText: 'Home Assistant 拒绝访问' }).waitFor();
  assert.equal(await page.locator('#voice-home-picker').count(), 0);
  // 单一连接流程的顺序：先写令牌，再写地址，最后才读列表
  assert.deepEqual(await page.evaluate(() => window.__calls.filter((c) => c.command !== 'voice_home_status').map((c) => c.command)),
    ['voice_home_token_save', 'voice_home_save', 'voice_home_discover']);
  assert.deepEqual(await page.evaluate(() => window.__calls.find((c) => c.command === 'voice_home_save').input.settings.entities), [], '连接时只存地址，不夹带未保存的勾选');
  await page.evaluate(() => { window.__failList = false; window.__calls.length = 0; });

  // 令牌已在上一步保存（凭据版本变了），这次只读列表；再点一次连接，令牌框已清空，不会重复保存令牌
  await page.locator('#voice-home-connect').click();
  await page.locator('#voice-home-picker').waitFor();
  const second = await page.evaluate(() => window.__calls.map((c) => c.command));
  assert.deepEqual(second, ['voice_home_discover'], '令牌与地址都没变时只读一次列表');

  // 勾选
  assert.equal(await page.locator('#voice-home-picker li').count(), 4);
  await page.getByLabel('搜索设备').fill('灯');
  assert.equal(await page.locator('#voice-home-picker li').count(), 2, '搜索按名称过滤');
  await page.getByLabel('搜索设备').fill('');
  await page.getByLabel('按类型筛选').selectOption('lock');
  assert.equal(await page.locator('#voice-home-picker li').count(), 1);
  assert.match(await page.locator('#voice-home-picker li').innerText(), /高风险，每次都要你批准/, '门锁标出高风险');
  await page.getByLabel('按类型筛选').selectOption('');
  await page.getByRole('checkbox', { name: /书桌灯/ }).check();
  await page.getByRole('checkbox', { name: /fan/ }).check();
  await page.getByRole('button', { name: '书桌灯', exact: true }).click();
  assert.equal(await page.getByLabel('语音别名（对小智说这个名字）').first().inputValue(), '书桌灯');
  await page.getByRole('button', { name: 'fan', exact: true }).click();
  assert.equal(await page.getByLabel('语音别名（对小智说这个名字）').first().inputValue(), 'fan', '没有显示名时用实体名兜底');
  // 勾选只改草稿，没点保存前不落盘
  assert.equal(await page.evaluate(() => window.__calls.filter((c) => c.command === 'voice_home_save').length), 0);
  // 手动输入收在“高级”里，作为兜底
  assert.equal(await page.locator('#voice-home-manual').evaluate((el) => el.open), false, '手动输入默认折叠');
  await page.locator('#voice-home-manual > summary').click();
  await page.getByLabel('设备 ID').fill('not an id');
  await page.getByRole('button', { name: '添加到已选设备' }).click();
  await page.getByRole('alert').filter({ hasText: '设备 ID 形如' }).waitFor();
  await page.getByLabel('设备 ID').fill('sensor.temperature');
  await page.getByRole('button', { name: '添加到已选设备' }).click();
  await page.getByRole('alert').filter({ hasText: '暂不支持这种设备类型' }).waitFor();
  await page.getByLabel('设备 ID').fill('cover.curtain');
  await page.getByRole('button', { name: '添加到已选设备' }).click();
  await page.getByRole('button', { name: 'curtain', exact: true }).click();
  await page.getByText('cover.curtain', { exact: true }).waitFor();
  await page.getByRole('button', { name: '保存所选设备' }).click();
  await page.waitForFunction(() => window.__calls.some((c) => c.command === 'voice_home_save'));
  const saved = await page.evaluate(() => window.__calls.find((c) => c.command === 'voice_home_save').input);
  assert.equal(saved.settings.base_url, 'https://ha.example.test:8123/');
  assert.deepEqual(saved.settings.entities.map((e) => [e.entity_id, e.alias, e.enabled, e.policy]), [
    ['light.desk', '书桌灯', true, 'ask'], ['switch.fan', 'fan', true, 'ask'], ['cover.curtain', 'curtain', true, 'ask'],
  ]);
  assert.equal(saved.settings.enabled, false, '保存白名单不会启用真实控制');
  // 令牌只经后端：页面文字、输入框值里都没有令牌
  assert.equal((await page.content()).includes(TOKEN), false, '页面里不出现令牌');
  const discoverCalls = await page.evaluate(() => window.__calls.filter((c) => c.command === 'voice_home_discover'));
  assert.ok(discoverCalls.every((c) => JSON.stringify(c.input) === '{"scope":"entities"}'), '读取设备列表只带 scope，不带令牌或地址');
  assert.equal(await page.locator('#voice-home-control-consent').innerText(), '开启家居语音控制', '开启控制仍是单独一步');
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, '桌面宽度无横向溢出');
  await page.getByRole("checkbox", { name: /玄关灯/ }).check();
  await page.locator("#voice-home-save-entities").click();
  await page.evaluate(() => window.renderHome("home/devices"));
  await page.locator("#voice-home-connect").waitFor({ state: "detached" });
  await page.locator(".home-name[aria-expanded=true]").waitFor({ state: "detached" });
  await page.getByText("固定每次问我").waitFor();
  const card = page.locator(".home-devices");
  assert.doesNotMatch(await card.innerText(), /light[.]desk|cover[.]curtain/);
  assert.equal(await card.locator('[aria-haspopup]').count(), 3);
  const desk = page.getByRole("button", { name: "书桌灯，每次问我" });
  await desk.press("Enter");
  await page.getByText("到电脑上批准后才执行").waitFor();
  await page.getByText("说完就做，不用批准").click();
  const dialog = page.getByTestId("app-dialog");
  await dialog.getByText(/小智听到就会执行，不再问你/).waitFor();
  await dialog.locator('[data-dialog-action="cancel"]').click();
  assert.equal(await page.evaluate(() => window.__calls.filter(c => c.input?.entity_ids).length), 0);
  await page.getByText("全部直接执行", { exact: true }).tap();
  await dialog.getByRole("button", { name: "改为直接执行", exact: true }).click();
  await page.getByText("全部改为每次问我").waitFor();
  assert.deepEqual(await page.evaluate(() => window.__calls.filter(c => c.input?.entity_ids).map(c => c.input.entity_ids)), [["light.desk", "light.hall"]]);
  await dialog.waitFor({ state: "detached" });
  for (const width of [1100, 768, 320]) {
    await page.setViewportSize({ width, height: 800 });
    await page.evaluate((w) => {

      document.documentElement.dataset.theme = w < 500 ? "dark" : "light";
      document.body.style.background = w < 500 ? "#111" : "#eee";
    }, width);
    await page.waitForFunction(w => document.documentElement.classList.contains("is-phone") === (w <= 900), width);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), String(width));
    assert.ok(await card.locator("button").evaluateAll(nodes => nodes.every(el => el.offsetHeight >= 44 && el.offsetWidth >= 44)));
    await card.screenshot({ path: join(tmpdir(), 'moss-home-' + width + '.png') });
  }
  await page.getByText("全部改为每次问我").tap();
  await desk.tap();
  await page.getByText("说完就做，不用批准").tap();
  await page.getByRole("button", { name: "书桌灯，直接执行" }).waitFor();
  assert.equal(await dialog.count(), 0);
  await page.getByRole("button", { name: "添加设备", exact: true }).tap();
  await page.locator("#voice-home-picker").waitFor();
  await page.evaluate(() => window.renderHome());
  await page.getByPlaceholder('https://ha.example.test:8123/').fill('https://other.example.test/');
  await page.locator('#voice-home-connect').click();
  await page.getByRole('button', { name: '书桌灯，每次问我' }).waitFor();
  await page.locator('#voice-home-save-entities').click();
  await page.waitForFunction(() => window.__calls.filter(c => c.input?.settings?.base_url === 'https://other.example.test/').length === 2);
  assert.ok(await page.evaluate(() => window.__calls.filter(c => c.input?.settings?.base_url === 'https://other.example.test/')
    .every(c => c.input.settings.entities.every(e => e.policy === 'ask'))));
  await page.evaluate(() => window.renderHome('home'));
  const approvals = page.locator('#home-approvals li');
  await approvals.nth(2).waitFor();
  assert.equal(await approvals.locator('details[open]').count(), 0);
  const approval = approvals.first();
  const known = await approval.innerText();
  assert.match(known, /打开书桌灯/);
  assert.match(known, /亮度：80/);
  assert.match(known, /transition：0/);
  assert.ok(known.includes('extra：{"mode":"eco"}'));
  assert.doesNotMatch(known, /light\.desk|turn_on|desk-digest/);
  assert.ok(await approval.getByRole('button').isDisabled());
  const missing = await approvals.nth(1).innerText();
  for (const text of ['climate.unknown', '调节温度', '温度：26', '风速：low']) assert.ok(missing.includes(text), text);
  const unknown = await approvals.nth(2).innerText();
  assert.match(unknown, /书桌灯/);
  assert.match(unknown, /light\.custom_scene/);
  assert.doesNotMatch(unknown, /无附加参数|动作参数|scene-digest/);
  await approval.locator('summary').click();
  const details = await approval.locator('details').innerText();
  for (const field of ['light.desk', 'light.turn_on', 'brightness', '80', 'desk-digest', '/api/services/light/turn_on']) {
    assert.ok(details.includes(field), field);
  }
  assert.equal(errors.length, 0, errors.join('\n'));
  console.log('Home card: click-only entity list, single connect flow, checkbox picker with search/domain filter, manual fallback, token never in page PASS');
} finally { await close(); }
