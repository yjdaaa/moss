import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Button, CardBlock, Check, Field, Group, Picker, PickerSelect, Row, Switch, Warn } from "../../ui/index.js";
import VoiceHomeApprovalCard from "./VoiceHomeApprovalCard.jsx";
import { useVoiceLeaveGuard } from "../../shared/voice/voiceLeave.js";
import { MAX_HOME_ENTITIES, parseMediaLines, useHomeAssistant } from "./useHomeAssistant.js";
import { deviceName, homeGroups } from "./homePolicy.js";
import "./voice-cards.css";
import "./home-policy.css";

export { useHomeAssistant };

const DOMAIN_LABEL = {
  light: "灯",
  switch: "开关",
  climate: "空调 / 温控",
  lock: "门锁",
  alarm_control_panel: "报警器",
  cover: "窗帘 / 卷帘",
  media_player: "播放器",
};
const RISKY_DOMAINS = new Set(["lock", "alarm_control_panel", "cover"]);
const PICKER_PAGE = 100;

function EntityPicker({ choices, selectedIds, disabled, full, onToggle }) {
  const [query, setQuery] = useState("");
  const [domain, setDomain] = useState("");
  const domains = useMemo(() => [...new Set(choices.map((item) => item.domain))], [choices]);
  const needle = query.trim().toLowerCase();
  const matched = useMemo(() => choices.filter((item) => (!domain || item.domain === domain)
    && (!needle || item.entity_id.toLowerCase().includes(needle) || item.name.toLowerCase().includes(needle))), [choices, domain, needle]);
  const shown = matched.slice(0, PICKER_PAGE);
  if (choices.length === 0) {
    return <p className="m-vc-muted" id="voice-home-picker-empty">Home Assistant 里没有读到可交给小智的设备（灯、开关、空调、门锁、窗帘、播放器等）。</p>;
  }
  return (
    <div id="voice-home-picker" className="m-vc-stack">
      <div className="m-vc-inline-form">
        <Field type="search" value={query} placeholder="搜索设备名称" aria-label="搜索设备" onChange={setQuery} />
        <PickerSelect
          style={{ width: "auto" }}
          title="按类型筛选"
          ariaLabel="按类型筛选"
          value={domain}
          options={[
            { value: "", label: "全部类型" },
            ...domains.map((item) => ({ value: item, label: DOMAIN_LABEL[item] || item })),
          ]}
          onSelect={setDomain}
        />
      </div>
      <ul className="m-vc-picker-list">
        {shown.map((item) => {
          const checked = selectedIds.has(item.entity_id);
          return (
            <li key={item.entity_id}>
              <Check
                checked={checked}
                disabled={disabled || (!checked && full)}
                onChange={() => onToggle(item, !checked)}
                label={deviceName(item)}
                description={`${DOMAIN_LABEL[item.domain] || item.domain}${RISKY_DOMAINS.has(item.domain) ? " · 高风险，每次都要你批准" : ""}`}
              />
            </li>
          );
        })}
      </ul>
      <p className="m-vc-muted" role="status">
        共读到 {choices.length} 台{matched.length !== choices.length ? `，符合筛选 ${matched.length} 台` : ""}
        {matched.length > shown.length ? `；只显示前 ${shown.length} 台，请用搜索缩小范围` : ""}
        {full ? `；最多选 ${MAX_HOME_ENTITIES} 台` : ""}
      </p>
    </div>
  );
}

const options = [
  { value: "ask", label: "每次问我", subtitle: "到电脑上批准后才执行" },
  { value: "allow", label: "直接执行", subtitle: "说完就做，不用批准" },
];

function DevicePolicy({ entity, disabled, setPolicy }) {
  const [open, setOpen] = useState(false);
  const anchor = useRef(null);
  const label = options.find((option) => option.value === entity.policy)?.label;
  return (
    <>
      <button ref={anchor} className="home-action" disabled={disabled}
        aria-label={`${deviceName(entity)}，${label}`} aria-haspopup="dialog" aria-expanded={open}
        onClick={() => setOpen(true)}>
        {label}<ChevronDown size={16} aria-hidden="true" />
      </button>
      {open && <Picker open anchorRef={anchor} title={deviceName(entity)} options={options}
        value={entity.policy} onClose={() => setOpen(false)} onSelect={(value) => setPolicy([entity], value)} />}
    </>
  );
}

export default function VoiceHomeCard({ active = true, section, go }) {
  const {
    form, setForm, baselineForm, choices, manualId, setManualId, loaded, revision, recoveryOnly,
    credentialConfigured, voiceReadEnabled, voiceControlEnabled, portableBackup,
    setPortableBackup, backupAudit, token, setToken, discovery, syncEnabled, setSyncEnabled,
    syncedAt, busy, message, error, reload, exportPortable, auditHistoricalBackup,
    restorePortable, revokeToken, connect, toggleChoice, revokeReadAccess, allowReadOnlyQuery,
    controlConsent, discover, update, addManual, remove, save, setPolicy, listDevices, isDirty,
  } = useHomeAssistant({ active });

  const [expanded, setExpanded] = useState("");
  const [adding, setAdding] = useState(false);
  const previous = useRef(section);
  useVoiceLeaveGuard(busy && "正在处理家居设置，请稍等。", true);
  useEffect(() => {
    if (previous.current === section) return;
    previous.current = section;
    setExpanded("");
    setAdding(false);
    setToken("");
    setManualId("");
    setSyncEnabled(false);
    setPortableBackup("");
    if (baselineForm) setForm(baselineForm);
  }, [section, baselineForm, setToken, setManualId, setSyncEnabled, setPortableBackup, setForm]);

  const selectedIds = new Set(form.entities.map((entity) => entity.entity_id));
  const connected = credentialConfigured && Boolean(baselineForm?.base_url);

  if (section === "home") {
    return (
      <>
        <Group>
          <Row title="连接 Home Assistant" value={connected ? "已连接" : "未连接"} chevron onClick={() => go("home/connect")} />
          <Row title="交给小智的设备" value={`${form.entities.length} 台`} chevron onClick={() => go("home/devices")} />
          <Row title="备份和恢复" chevron onClick={() => go("home/backup")} />
        </Group>
        {recoveryOnly && <Warn>旧令牌无法解密。请重新连接或恢复配置。查询和控制已禁用。</Warn>}
        <Group note="小智只能访问你选的设备。默认每次问你，可按设备改为直接执行，结果不明时不会自动重发。">
          <Row
            title="允许查询设备状态"
            trailing={
              <Switch
                label="允许查询设备状态"
                checked={voiceReadEnabled}
                disabled={!loaded || busy || recoveryOnly || !connected}
                onChange={(on) => (on ? allowReadOnlyQuery() : revokeReadAccess())}
              />
            }
          />
          <Row
            title="允许语音控制"
            trailing={
              <Switch
                label="允许语音控制"
                checked={voiceControlEnabled}
                disabled={!loaded || busy || recoveryOnly || !connected}
                onChange={controlConsent}
              />
            }
          />
        </Group>
        {message && <p className="m-vc-ok" role="status">{message}</p>}
        {error && <Warn tone="error">{error}</Warn>}
        <Group id="home-approvals" label="等我同意的"><VoiceHomeApprovalCard active={active} entities={baselineForm?.entities} /></Group>
      </>
    );
  }

  return (
    <section className="m-vc-card" aria-label="Home Assistant 离线白名单">
      {(!section || section === "home/connect") && (
        <Group>
          <CardBlock className="m-vc-stack">
            <div className="m-vc-head">
              <p className="m-vc-muted">填好令牌和地址，点“连接并读取设备”，再勾选要交给小智的设备。语音控制需要你明确开启，默认每次问你。</p>
            </div>
            {recoveryOnly && (
              <Warn tone="error" role="alert">
                检测到旧 HA 令牌密文无法由当前系统账户解密。设备查询和控制均已禁用。请先使用下方安全配置备份恢复（会撤销旧密文与授权），或重新设置长期访问令牌；不能继续使用旧审批。
              </Warn>
            )}
            <p className="m-vc-muted" role="status" id="voice-home-connection-state">
              {connected ? "已设置令牌和地址" : credentialConfigured ? "令牌已设置，还没填地址" : "还没连接"}
            </p>
            <Field
              type="password"
              label={`长期访问令牌${credentialConfigured ? "（已设置；留空表示不更换）" : ""}`}
              value={token}
              disabled={!loaded || busy}
              autoComplete="new-password"
              onChange={setToken}
              placeholder={credentialConfigured ? "不更换就留空" : "粘贴长期访问令牌"}
            />
            <Field
              label="Home Assistant HTTPS 地址"
              value={form.base_url}
              disabled={!loaded || busy}
              autoComplete="off"
              placeholder="https://ha.example.test:8123/"
              onChange={(val) => setForm((current) => ({ ...current, base_url: val }))}
            />
            <div className="m-vc-row">
              <Button variant="pri" id="voice-home-connect" busy={busy} disabled={!loaded || busy} onClick={connect}>
                {busy ? "正在连接…" : "连接并读取设备"}
              </Button>
              {credentialConfigured && (
                <Button variant="sec" disabled={!loaded || busy} onClick={revokeToken}>撤销令牌</Button>
              )}
            </div>
            <p className="m-vc-muted">令牌只保存在本机，不会回显。点连接才会读取一次设备列表（只读，不控制任何设备）；更换令牌或地址会撤销现有授权。</p>
          </CardBlock>
          {section && choices && <Row title="选择交给小智的设备" chevron onClick={() => go("home/devices")} />}
        </Group>
      )}

      {message && <p className="m-vc-ok" role="status">{message}</p>}
      {error && <Warn tone="error" role="alert">{error}</Warn>}

      {(!section || section === "home/backup") && (
        <details className="m-vc-fold" open={recoveryOnly || Boolean(section)}>
          <summary>
            <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
            <span>备份与迁移</span>
          </summary>
          <div className="m-vc-fold-body">
            <p className="m-vc-muted">这里只导出已保存的 HTTPS 地址和白名单，不导出令牌、本机加密凭据、审批或设备授权；不要直接复制数据库文件当作凭据备份。</p>
            <div className="m-vc-row">
              <Button size="sm" variant="sec" disabled={!loaded || busy} onClick={exportPortable}>生成脱敏配置备份</Button>
              <Button size="sm" variant="sec" disabled={busy} onClick={auditHistoricalBackup}>选择历史备份文件并审计（只读）</Button>
              <Button size="sm" variant="sec" disabled={!loaded || busy || !portableBackup.trim() || portableBackup.length > 65536} onClick={restorePortable}>
                从粘贴的备份恢复（撤销旧令牌）
              </Button>
            </div>
            {backupAudit && (
              <Warn role="status">
                历史文件只读审计：{backupAudit.risk === "suspected_legacy_credential" ? "疑似包含旧访问令牌" : backupAudit.risk === "encrypted_credential_material" ? "包含凭据加密材料标记" : "无法确认安全，按敏感文件处理"}；读取 {backupAudit.inspected_bytes} 字节。请勿公开分享；若疑似泄漏应在 HA 服务端撤销并更换令牌。未读取或显示令牌内容。
              </Warn>
            )}
            <Field
              type="textarea"
              label="配置备份 JSON（手动复制或粘贴，最多 64 KiB）"
              value={portableBackup}
              disabled={busy}
              rows={5}
              spellCheck={false}
              onChange={setPortableBackup}
            />
            <p className="m-vc-muted">恢复后所有实体处于未选中状态，控制权限不自动启用，必须重新输入令牌并重新审批。</p>
          </div>
        </details>
      )}

      {(!section || section === "home/devices") && (
        <details className="m-vc-fold">
          <summary>
            <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
            <span>只读查询与同步</span>
          </summary>
          <div className="m-vc-fold-body">
            <p className="m-vc-muted">只发送 GET 读取白名单设备的当前状态，不自动添加设备、不执行任何动作。</p>
            <p className="m-vc-item-text">小智查询家里状态：{voiceReadEnabled ? "已允许" : "未允许"}。该授权绑定当前白名单与令牌版本，任何变更都会使旧授权失效。</p>
            {voiceReadEnabled ? (
              <div className="m-vc-row">
                <Button size="sm" variant="sec" disabled={!loaded || busy || !credentialConfigured || !form.base_url.trim()} onClick={discover} id="voice-home-read-sync">
                  重新同步设备状态
                </Button>
                <Button size="sm" variant="sec" disabled={!loaded || busy} onClick={revokeReadAccess} id="voice-home-read-revoke">
                  撤销查询权限
                </Button>
              </div>
            ) : (
              <div>
                <Button size="sm" variant="sec" disabled={!loaded || busy || !credentialConfigured || !form.base_url.trim()} onClick={allowReadOnlyQuery} id="voice-home-read-allow" title="允许后立即做一次只读同步">
                  允许小智查询家里的状态（只读）
                </Button>
              </div>
            )}
            <Check
              checked={syncEnabled}
              disabled={!loaded || busy || !credentialConfigured || !revision}
              onChange={setSyncEnabled}
              label="开启每 15 秒只读刷新（关闭窗口或改变授权后停止）"
            />
            {syncedAt && <p className="m-vc-muted" role="status">上次只读同步时间：{syncedAt}</p>}
            {Array.isArray(discovery) && (
              <ul className="m-vc-list" aria-label="Home Assistant 已选设备的同步状态">
                {discovery.map((entity) => (
                  <li key={entity.entity_id} className="m-vc-item">
                    <strong>{deviceName(form.entities.find((item) => item.entity_id === entity.entity_id) || entity)}</strong>：{entity.state}
                    {entity.actions_available?.length ? ` · 可用服务：${entity.actions_available.join("、")}` : " · 无可用控制服务"}
                  </li>
                ))}
              </ul>
            )}
          </div>
        </details>
      )}
      {(!section || section === "home/devices") && (
        <div className="home-devices">
          {homeGroups(form.entities).map(({ label, items, fixed, next }) => {
            const saved = (item) => baselineForm?.entities.find((old) => old.entity_id === item.entity_id);
            const disabled = busy || !loaded || recoveryOnly;
            return (
              <Group key={label} label={
                <div className="home-heading">
                  <span>{label}</span>
                  {fixed ? <span>固定每次问我</span> : items.length >= 2 && (
                    <button className="home-action" disabled={disabled || items.some(({ entity }) => !saved(entity))}
                      onClick={() => setPolicy(items.map(({ entity }) => saved(entity)), next)}>
                      {next === "allow" ? "全部直接执行" : "全部改为每次问我"}
                    </button>
                  )}
                </div>
              }>
                {items.map(({ entity, index }) => {
                  const open = expanded === entity.entity_id;
                  const original = saved(entity);
                  return (
                    <React.Fragment key={entity.entity_id}>
                      <Row title={
                        <button className="home-action home-name" aria-expanded={open}
                          onClick={() => setExpanded(open ? "" : entity.entity_id)}>
                          {deviceName(original || entity)}
                        </button>
                      } subtitle={!original ? "保存后可设置" : !entity.enabled ? "未启用" : null}
                      trailing={fixed ? "每次问我" : <DevicePolicy entity={original || entity}
                        disabled={disabled || !original} setPolicy={setPolicy} />} />
                      {open && (
                        <CardBlock className="m-vc-stack">
                          <strong className="m-mono">{entity.entity_id}</strong>
                          <Field
                            label="语音别名（对小智说这个名字）"
                            value={entity.alias}
                            disabled={!loaded || busy}
                            placeholder="例如书桌灯"
                            onChange={(val) => update(index, { alias: val })}
                          />
                          <Check
                            checked={entity.enabled}
                            disabled={!loaded || busy}
                            onChange={(checked) => update(index, { enabled: checked })}
                            label="允许小智使用这台设备"
                          />
                          {entity.entity_id.startsWith("media_player.") && (
                            <Field
                              type="textarea"
                              label="本地音乐白名单，每行 library_ID|music 或 library_ID|playlist"
                              value={entity.media_text ?? (entity.media || []).map((m) => `${m.id}|${m.media_type}`).join("\n")}
                              disabled={!loaded || busy}
                              onChange={(raw) => update(index, { media_text: raw, media: parseMediaLines(raw) })}
                            />
                          )}
                          <Button variant="ghost" disabled={disabled} onClick={() => remove(index)}>移除设备</Button>
                        </CardBlock>
                      )}
                    </React.Fragment>
                  );
                })}
              </Group>
            );
          })}
          <Group>
            <Row title="添加设备" chevron aria-expanded={adding} disabled={!loaded || busy}
              onClick={() => { setAdding(!adding); if (!adding) void listDevices(); }} />
            {(adding || !section) && <CardBlock className="m-vc-stack">
            {choices ? (
              <EntityPicker
                choices={choices}
                selectedIds={selectedIds}
                disabled={!loaded || busy}
                full={form.entities.length >= MAX_HOME_ENTITIES}
                onToggle={toggleChoice}
              />
            ) : (
              <p className="m-vc-muted" id="voice-home-picker-hint">连接成功后，这里会列出 Home Assistant 里的设备供你勾选。</p>
            )}

            <details className="m-vc-fold m-vc-fold-flat" id="voice-home-manual">
              <summary>
                <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
                <span>高级：手动输入设备 ID</span>
              </summary>
              <div className="m-vc-fold-body">
                <p className="m-vc-muted">读取不到想要的设备时，可以手动补一个，形如 light.desk。</p>
                <div className="m-vc-inline-form">
                  <Field value={manualId} disabled={!loaded || busy} placeholder="例如 light.desk" aria-label="设备 ID" onChange={setManualId} />
                  <Button variant="sec" disabled={!loaded || busy || !manualId.trim() || form.entities.length >= MAX_HOME_ENTITIES} onClick={addManual}>
                    添加到已选设备
                  </Button>
                </div>
              </div>
            </details>

            </CardBlock>}
          </Group>
          {(isDirty || !section) && <>
            <p className="m-vc-muted">保存设备或详情后，需重新开启查询和语音控制。单独更改执行方式立即生效，不影响开关。</p>
            <Button variant="sec" id="voice-home-save-entities" disabled={!loaded || busy} onClick={save}>
              {busy ? "正在保存…" : "保存所选设备"}
            </Button>
          </>}
          {(error || !section) && <Button variant="sec" disabled={busy} onClick={reload}>重新加载设备设置</Button>}
          {!section && <Button variant="pri" disabled={!loaded || busy} onClick={() => controlConsent(!voiceControlEnabled)} id="voice-home-control-consent">
            {voiceControlEnabled ? "关闭家居语音控制" : "开启家居语音控制"}
          </Button>}
        </div>
      )}
    </section>
  );
}
