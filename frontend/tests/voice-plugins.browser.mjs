// Actual React with a fake native bridge; no providers, accounts or devices.
import assert from 'node:assert/strict';
import { openTestPage, registerFixtureMount } from './_harness.mjs';

const { fixtureUrl, page, close } = await openTestPage({ viewport: { width: 1100, height: 900 } });
try {
  const errors=[];page.on('pageerror',e=>errors.push(e.message));
  await registerFixtureMount(page, async ({ React, createRoot, rootEl }) => {
    const { useState } = React;
    const { default: Card } = await import('/src/features/voice/VoicePluginsCard.jsx');
    function Host() {
      const [active, setActive] = useState(true);
      const [status, setStatus] = useState(null);
      window.__setCardActive = setActive;
      window.__setCardStatus = setStatus;
      return React.createElement(Card, { active, status });
    }
    createRoot(rootEl).render(React.createElement(Host));
  });
  await page.addInitScript(()=>{
    window.__calls=[];window.__statusCount=0;window.__failSave=true;
    window.__confirms=[];window.__confirmAnswer=true;
    window.confirm=async(message)=>{window.__confirms.push(String(message));return window.__confirmAnswer;};
    // Older settings intentionally lack Metaso & llm_web_search fields; status contains bools,
    // never existing credential text.
    let settings=JSON.parse(sessionStorage.getItem('__mock_settings')||'null')||{search_host:'https://api.tavily.com',search_enabled:false};
    let keys={weather:false,search:true,metaso:false,exa:false,keenable:false,rag:false};
    let llm_native_search={configured:true,supported:true,vendor:'阿里云百炼 / 千问',model:'qwen-plus',unsupported_observed:false};
    window.__setLlmNativeSearch=(next)=>{llm_native_search=next;};
    window.__setLegacyWeather=(enabled)=>{settings={...settings,weather_enabled:enabled,weather_host:enabled?'https://weather.example.org':''};sessionStorage.setItem('__mock_settings',JSON.stringify(settings));};
    window.__setLegacyNews=(enabled)=>{settings={...settings,news_enabled:enabled,news_sources:enabled?[{id:'tech',url:'https://example.org/rss.xml'}]:[]};sessionStorage.setItem('__mock_settings',JSON.stringify(settings));};
    window.__TAURI__={core:{invoke:async(command,{input}={})=>{
      if(command==='voice_plugins_status'){window.__statusCount+=1;return {settings,keys,system_utc_offset_minutes:-300,llm_native_search};}
      if(command!=='voice_plugins_save')throw Error('Unexpected native command');
      window.__calls.push(input);
      if(window.__failSave)throw {message:'合成保存失败，原配置保留'};
      settings=input.settings;
      for(const [kind,change] of Object.entries(input.keys)){
        if(change.action==='set')keys[kind]=true;
        if(change.action==='clear')keys[kind]=false;
      }
      return {settings,keys,system_utc_offset_minutes:-300,llm_native_search};
    }}};
  });
  await page.goto(fixtureUrl);
  await page.getByRole('button',{name:'保存联网查询插件'}).waitFor();
  assert.ok(await page.getByRole('button',{name:'保存联网查询插件'}).isDisabled());

  // 1) 默认全关，精简掉旧版冗余下拉，直接展示大模型自带联网状态与本机农历
  assert.equal(await page.getByLabel('要设置的服务').count(),0,'不再显示 5 项服务下拉菜单');
  assert.equal(await page.locator('summary').filter({hasText:'旧版接口'}).count(),0,'未配置旧版天气/RSS/RAGFlow 时不展示旧版折叠项');
  assert.match(await page.locator('body').innerText(),/当前大模型（阿里云百炼 \/ 千问 · qwen-plus）自带联网/,'实时展示当前大模型支持自带联网');
  for(const checkbox of await page.getByRole('checkbox').all())assert.equal(await checkbox.isChecked(),false);

  // 2) 本机农历时区默认跟随电脑系统，手动模式校验
  const lunarSummary=page.locator('summary').filter({hasText:'时区（当前：'});
  assert.match(await lunarSummary.innerText(),/跟随电脑系统 UTC-5/,'首次读取按电脑系统时区展示');
  await lunarSummary.click();
  assert.equal(await page.getByLabel('农历计算时区').inputValue(),'system','默认跟随电脑系统时区');
  assert.equal(await page.getByLabel(/时区 UTC 偏移/).count(),0,'跟随系统时区时不铺开手动输入框');
  await page.getByLabel('农历计算时区').selectOption('custom');
  assert.equal(await page.getByLabel(/时区 UTC 偏移/).inputValue(),'-300','首次切手动时预填当前电脑时区');
  await page.getByLabel(/时区 UTC 偏移/).fill('480');
  await page.getByLabel('农历计算时区').selectOption('system');

  // 3) 第三方联网搜索补充（Tavily / 秘塔）按需展开与 Keep/Set/Clear 密钥闭环
  assert.equal(await page.getByLabel('搜索服务').count(),0,'未展开第三方搜索补充时不显示搜索表单');
  await page.locator('summary').filter({hasText:'第三方联网搜索补充'}).click();
  await page.getByLabel('搜索服务').waitFor();
  assert.equal(await page.getByLabel('搜索服务').inputValue(),'tavily');
  assert.equal(await page.getByLabel('秘塔 API 地址',{exact:true}).count(),0,'未选择的服务商不显示输入框');
  // Exa / Keenable 只有官方地址，只填各自密钥，来回切换草稿互不覆盖
  for(const [id,name] of [['exa','Exa'],['keenable','Keenable']]){
    await page.getByLabel('搜索服务').selectOption(id);
    assert.equal(await page.getByLabel(/API 地址/).count(),0,`${name} 不显示地址输入框`);
    await page.getByLabel(`${name} API 密钥 密钥操作`).selectOption('set');
    await page.getByLabel(`${name} API 密钥 新密钥`).fill(`FAKE_${id}_ONLY`);
  }
  await page.getByLabel('搜索服务').selectOption('exa');
  assert.equal(await page.getByLabel('Exa API 密钥 新密钥').inputValue(),'FAKE_exa_ONLY');
  await page.getByLabel('搜索服务').selectOption('metaso');
  assert.equal(await page.getByLabel('秘塔 API 地址',{exact:true}).inputValue(),'https://metaso.cn');
  assert.equal(await page.getByLabel('Tavily API 地址').count(),0);
  await page.getByLabel('秘塔 API 密钥 密钥操作').selectOption('set');
  const draft=page.getByLabel('秘塔 API 密钥 新密钥');
  await draft.fill('NV11_FAKE_METASO_ONLY');assert.equal(await draft.getAttribute('type'),'password');
  await page.getByLabel('秘塔 API 密钥 密钥操作').selectOption('set');
  assert.equal(await draft.inputValue(),'NV11_FAKE_METASO_ONLY','选回同一项不清掉已填的密钥');
  await page.getByLabel(/启用大模型原生联网搜索/).check();
  await page.getByLabel('启用联网搜索',{exact:true}).check();
  const save=page.getByRole('button',{name:'保存联网查询插件',exact:true});await save.click();
  await page.getByRole('alert').filter({hasText:'合成保存失败'}).waitFor();
  assert.equal(await page.getByLabel('搜索服务').inputValue(),'metaso');assert.equal(await draft.inputValue(),'NV11_FAKE_METASO_ONLY');
  let payload=await page.evaluate(()=>window.__calls.at(-1));
  assert.equal(payload.settings.llm_web_search,true);
  assert.equal(payload.settings.search_provider,'metaso');
  assert.deepEqual(payload.keys.metaso,{action:'set',value:'NV11_FAKE_METASO_ONLY'});
  assert.deepEqual(payload.keys.exa,{action:'set',value:'FAKE_exa_ONLY'});
  assert.deepEqual(payload.keys.keenable,{action:'set',value:'FAKE_keenable_ONLY'});
  assert.deepEqual(payload.keys.search,{action:'keep',value:''});
  assert(!JSON.stringify(payload.settings).includes('NV11_FAKE_METASO_ONLY'));

  await page.evaluate(()=>{window.__failSave=false;});
  await save.click();
  await page.getByRole('status').filter({hasText:'插件设置已保存'}).waitFor();
  assert.equal(await page.getByLabel('秘塔 API 密钥 密钥操作').inputValue(),'keep');assert.equal(await draft.count(),0);
  assert.equal(await page.getByRole('alert').count(),0);
  assert(!(await page.locator('body').innerText()).includes('NV11_FAKE_METASO_ONLY'));

  // 跨标签切换模型再切回（不点保存）：收起时不发请求，展开回显最新大模型支持态且不冲掉未保存草稿
  await page.getByLabel('启用联网搜索',{exact:true}).uncheck();
  await page.evaluate(()=>{window.__setCardActive(false);});
  const countWhileHidden=await page.evaluate(()=>window.__statusCount);
  await page.evaluate(()=>{
    window.__setLlmNativeSearch({configured:true,supported:false,vendor:null,model:'deepseek-chat',unsupported_observed:false});
    window.__setCardStatus({models:{llm:{model:'deepseek-chat',active_id:'p2'}}});
  });
  assert.equal(await page.evaluate(()=>window.__statusCount),countWhileHidden,'收起状态不拉取敏感插件状态');
  await page.evaluate(()=>{window.__setCardActive(true);});
  await page.waitForFunction(()=>document.body.innerText.includes('当前大模型（deepseek-chat）不带原生联网'));
  assert.equal(await page.getByLabel('启用联网搜索',{exact:true}).isChecked(),false,'刷新大模型支持态不冲掉未保存勾选草稿');

  // 保持展开期间小智完成一轮对话并实测触发 400 回退（timings.at_ms 更新）：无需重开或点保存自动刷新提示
  await page.evaluate(()=>{
    window.__setLlmNativeSearch({configured:true,supported:false,vendor:'阿里云百炼 / 千问',model:'qwen-vl-test',unsupported_observed:true});
    window.__setCardStatus({models:{llm:{model:'qwen-vl-test',active_id:'p1'}},timings:[{at_ms:1700000001,turn:1}]});
  });
  await page.waitForFunction(()=>document.body.innerText.includes('实测不支持服务端原生联网（已自动跳过）'));

  assert.equal(await page.evaluate(()=>window.__confirms.length),0,'设置、保留密钥的保存不弹确认');
  await page.getByLabel('秘塔 API 密钥 密钥操作').selectOption('clear');
  const callsBeforeClear=await page.evaluate(()=>window.__calls.length);
  await page.evaluate(()=>{window.__confirmAnswer=false;});
  await save.click();
  await page.waitForFunction(()=>window.__confirms.length===1);
  assert.match(await page.evaluate(()=>window.__confirms[0]),/秘塔 API 密钥.*不能恢复/,'清除密钥确认写明删哪个密钥且不可恢复');
  assert.equal(await page.evaluate(()=>window.__calls.length),callsBeforeClear,'取消确认时不保存、不清除密钥');
  assert.equal(await page.getByLabel('秘塔 API 密钥 密钥操作').inputValue(),'clear','取消后保留所选的清除操作');
  await page.evaluate(()=>{window.__confirmAnswer=true;});
  await save.click();
  await page.waitForFunction(()=>window.__calls.at(-1)?.keys.metaso.action==='clear');
  await page.getByRole('status').filter({hasText:'插件设置已保存'}).waitFor();
  payload=await page.evaluate(()=>window.__calls.at(-1));assert.equal(payload.settings.search_enabled,false);assert.equal(payload.keys.search.action,'keep');
  assert.equal(payload.settings.lunar_timezone_custom,false,'未手动指定时保存为跟随电脑系统时区');
  assert.equal(payload.settings.lunar_utc_offset_minutes,-300,'跟随电脑系统时同步当前电脑偏移');

  // 4) 本机农历手动时区输入校验与保存
  await page.getByLabel('启用本机农历').check();
  await page.getByLabel('农历计算时区').selectOption('custom');
  await page.getByLabel(/时区 UTC 偏移/).fill('');
  assert.match(await lunarSummary.innerText(),/手动固定 未填写/,'清空时显示未填写而非误显 UTC+0');
  await page.getByLabel(/时区 UTC 偏移/).fill('5.5');
  await save.click();
  await page.getByRole('alert').filter({hasText:'整数分钟'}).waitFor();
  await page.getByLabel(/时区 UTC 偏移/).fill('480');
  await save.click();
  await page.waitForFunction(()=>window.__calls.at(-1)?.settings?.lunar_timezone_custom===true);
  payload=await page.evaluate(()=>window.__calls.at(-1));
  assert.equal(payload.settings.lunar_timezone_custom,true,'手动设置后以用户指定时区为准');
  assert.equal(payload.settings.lunar_utc_offset_minutes,480);

  // 5) 历史已启用旧版接口时（重开页面读取旧配置）仍保留可折叠关闭入口；清空草稿未保存前不闪退卸载，保存成功后才收起
  await page.evaluate(()=>{window.__setLegacyNews(true);});
  await page.reload();
  const legacySummary=page.locator('summary').filter({hasText:'已配置的旧版接口'});
  await legacySummary.waitFor();
  await legacySummary.click();
  await page.getByLabel('启用新闻 RSS').uncheck();
  await page.getByLabel(/新闻来源/).fill('');
  assert.equal(await legacySummary.count(),1,'清空无密钥旧版接口草稿但尚未保存时，折叠区与输入框保持挂载不闪退');
  assert.equal(await page.getByLabel(/新闻来源/).count(),1);
  await page.evaluate(()=>{window.__failSave=true;});
  await save.click();
  await page.getByRole('alert').filter({hasText:'合成保存失败'}).waitFor();
  assert.equal(await legacySummary.count(),1,'保存失败时旧版接口折叠区继续保留供用户修正或重试');
  await page.evaluate(()=>{window.__failSave=false;});
  await save.click();
  await page.getByRole('status').filter({hasText:'插件设置已保存'}).waitFor();
  assert.equal(await legacySummary.count(),0,'确认清空并保存成功后，旧版接口折叠区自动收起隐藏');

  await page.setViewportSize({width:390,height:900});
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),'NV11 narrow viewport overflow');
  if(process.argv[2])await page.screenshot({path:process.argv[2],fullPage:true});
  assert.deepEqual(errors,[]);console.log('NV11 actual React: native LLM search + local lunar + fallback search + legacy compat + narrow layout PASS');
}finally{await close();}
