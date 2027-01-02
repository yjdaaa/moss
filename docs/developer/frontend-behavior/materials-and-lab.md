# 材料实验室、首次标定向导与机器实测参数行为契约

> 所属总索引：[`frontend-behavior.md`](../frontend-behavior.md)（本文件收录原 `§6` 中材料实验室专用条目；对应 `frontend/src/features/materials/`、`shared/materials/`）。

## 6. 材料实验室必须保留的行为（原 §6 分片）

- 材料下拉来自 `/api/ui/material-options`，只暴露材料名与厚度，不暴露功率/速度。
- 材料实验室与跨页联动闭环（2026-11-11）：
  - ① `MaterialsPage` / `MaterialDetailPage` / `MaterialRecipeSheet` / `AddMaterialSheet` / `TestBurnSheet` 在保存、删除、导入或选定标定格成功后统一通过 `materialSelectState.js::notifyMaterialsUpdated` 向 `BroadcastChannel`（`laser-material-library-v1`）广播 `materials-updated`，创作会话、画板与材料页三端双向实时刷新并重新拉取推荐功率/速度/遍数；
  - ② `materialLabState.js` 保持刷新后当前选中的材料与厚度不跳回首项，切换到未保存参数的模式时重置为干净初始值并标明“该模式未存”，提供材料别名输入、按名称/别名搜索、多厚度材料单厚度删除与「去工作台使用」直达入口；
  - ③ 校准矩阵支持光栅雕刻 / 轮廓扫描 / 边缘切割三模式联动、参数改动过期拦截（`isMatrixStale`）、标定刀路导出、网络 Telnet 与 USB 串口双连接模式（共享工作台 `laser-forge-*` 存储键）及发送前 `showConfirm` 安全确认；
  - ④ 材料库 JSON 导入先清空 `input.value` 支持重选同文件，自动解包 `{library}` 外层包装，并通过 `showChoice` 提供「合并到现有库（`import_mode:"merge"`）」与二次确认后的「替换整个库（`import_mode:"replace"`）」。
- 多厚度保存由后端单次 `/api/material-lab/manage` 原子完成，前端不循环发送 N 次请求；`AddMaterialSheet` / `MaterialRecipeSheet` 的推荐速度输入与全站统一为 `mm/min`（新建默认 `1500 mm/min`，旁附折算 `mm/s` 提示，直接写入 `feed_rate` 无取整漂移）；
  - 增删厚度规格通过 `materialPayloads.js` 与 `MaterialDetailPage` 保留各厚度既有精细参数并同步清理移除的厚度；试刻入口复用统一的 `DeviceConnectionModal`，挂载不自行枚举覆写全局已存串口，弹窗串口下拉提供 `__custom__` 手动输入项与唯一共享常量 `SERIAL_BAUDRATES`，刷新串口仅在尚未保存串口时填首项、绝不覆盖已存非空串口。
- **精细校准（原首次标定向导）**（r40，2026-11-16 用户决定；r58，2026-11-23；已迁入 `features/materials/FineCalibrationPage.jsx` / `FineCalibrationSheet.jsx`，状态函数在 `calibrationWizard.js`）：
  - 切换材料或厚度（`materialKey` 变化）时自动清空当前步骤未提交的测量与过扫描草稿、且过扫描保存区要求 `pattern && overscanAnswer === "dark"` 同时满足以防跨材料串台写入；
  - 精细校准页与弹层按六步列出各项（`FineCalibrationPage.jsx` / `FineCalibrationSheet.jsx`），完成或跳过状态通过 `calibrationWizard.js` 持久化。六步依次为
  - ① 线距测试
  - ② 功率 × 速度矩阵（两步只把右侧校准矩阵设好——光栅、线距测试 / 功率 × 速度轴——由用户照常生成、【发送测试】确认、点选格子；光栅选格写回成功即标记完成）
  - ③ 双向扫描偏移（向导生成 `test_type=scan_offset` 方块，可填测试速度；刻完逐个速度填错位，“存进扫描偏移表”并进本机填充设置的速度表，同速度替换）
  - ④ 过扫描检查（`overscan`，带当前填充设置；“均匀”即完成，“仍然发黑”给出填机器加速度或加大过扫描的建议并可把新过扫描存进光栅条目）
  - ⑤ 切缝补偿（`kerf`，填切下方块边长，显示“切缝宽 w → 补偿 (20 − 实测) ÷ 2”，存进该厚度切割条目）
  - ⑥ 工时校准（读 `GET /api/time-calibration` 说明各台机器状态，可清除）。
  - 向导生成的图案显示在右侧矩阵面板（格子不可点选，提示回向导填结果，不受矩阵输入框的“已过期”判断），发送只能点【发送测试】并经 `buildMatrixConfirmPrompt` 确认框（`wizardPatternLine` 写明图案；切缝会切穿材料）；向导从不自动发送。
  - 每步可跳过、可重做；进度存 `localStorage` 的 `moss.calibrationWizard.v1`：跟机器的步骤（③⑥）一份，跟材料的步骤按“材料|厚度”分开；测量结果写回生成测试时绑定的材料与参数来源条目（`patternSaveTarget`：记录的 `surface_entry` / `matched_thickness_mm`，参数回退到“表面通用”或最近厚度时写回那一条并在提示里写明，2026-11-17 技术书 r43）；光栅选格的完成标记按材料库原始厚度键记（如 `3.0`），与向导读取一致。局域网只读时只能查看。
- **材料库没读到时停用写入**（2026-12-24，融合技术书 r136，`features/materials/useMaterialLibrary.js`、`MaterialsPage.jsx`、`AddMaterialSheet.jsx`、`MaterialRecipeSheet.jsx`）：`libraryReady` = 已成功读到过且最近一次读取没失败。
  - 不成立时不显示“共 N 种材料”和“材料库为空”，`#lab-load-error` 带「重试」`#lab-load-retry`；新建、导入、套用最近、保存、存为表面通用停用，管理材料与删厚度不显示，因为此时表单里是默认值，保存或新建同名材料会盖掉库里真实参数。
  - 导出由后端当场重读、只读不写，仍可点；标定向导与矩阵选格写回的是实测值，后端写入前也会重读材料库、读不到就拒绝，不受影响。
  - 浏览器测试 `tests/desktop-clarity.browser.mjs`。
- 材料测试与材料库对齐 LightBurn（2026-11-16，技术书 r37；2026-11-23 r59 布局与功率百分比统一；2026-12-13 r108 第 2 步新增综合测试卡）：
  - ① 校准矩阵在 `.lab-grid-2`（功率区间、速度区间、行列，6 个输入框顺序不变）下方新增 `.lab-test-axes`：测试类型（参数网格 / 线距测试 / 综合测试卡（功率×速度 + 灰阶条 + 定位标记），其中线距测试与综合测试卡只在光栅模式出现）、列参数与行参数（功率 / 速度 / 线距 / 遍数，线距只在光栅模式可选，默认列 = 功率、行 = 速度）、按需出现的线距区间与遍数区间、“刻行列标注”勾选（默认开），各轴 `<label>` 与 `<select>`/`<input>` 互为兄弟节点包裹在 `.lab-axis-field` 内以免被标签省略规则截断；
  - 线距测试显示起止线距与方块数（默认 0.08 ~ 0.16 mm、9 块）；
  - 综合测试卡显示「激光器类型」下拉 `#lab-laser-class`（`二极管 5–10W` / `二极管 20W 以上` / `CO2 激光管`，默认读 `GET /api/machines` 并经 `linkCheckTarget` / `findRegisteredMachine` 匹配当前连接机器的 `laser_class`，未登记或未设置时回落 `diode_low`；修改后同步发 `POST /api/machines {action:"set_laser_class", target, laser_class}` 写入名册，机器未登记或局域网只读时仅用于本次请求、不报错打扰）与行列输入（默认 5×5），请求体带 `test_type:"card"` 与 `laser_class`（不传手填功率/速度上下限，由后端按激光器类型、当前材料推荐与机器最大速度自动计算）。
  - 离开光栅模式时自动把线距测试 / 综合测试卡 / 线距轴换回默认。
  - ② **材料与试刻功率统一为 `0–100%` 显示与输入**（`MaterialRecipeSheet.jsx` / `TestBurnSheet.jsx` + `materialLabState.js` 的 `powerScaleToPercent` / `percentToPowerScale` / `formatPowerScaleHint`）：前端以 `0–100%`（最多保留一位小数，`×10 / ÷10` 往返无漂移；越界输入不静默钳成 `100%`，由校验报错拦截）展示激光功率与校准矩阵功率区间，输入框旁小字标注对应 S 值（如 `对应 S420 / 1000`、`对应 S100~S600`），**后端存储与 API 契约（`0–1000`）完全不变**；
  - 请求体由 `materialLabState.js::buildMatrixPreviewPayload` 构造（默认请求只比旧版多 `x_axis`/`y_axis`/`labels`），两轴相同、线距或综合测试卡用于非光栅、功率越界等在前端先拦下；`matrixInputSignature` 纳入新字段（含综合测试卡的 `laserClass`），改任一项旧矩阵即过期。
  - ③ 试刻预览面板（`TestBurnBoard.jsx`）按实物方向排列每格序号与列 / 行参数值（与刻在样板上的 `x_label`/`y_label` 一致），悬停显示百分比与 S 值、线距及“第 N 个加工”，综合测试卡展示外框尺寸、激光器类型与卡上三部分内容，生成成功提示区分“综合测试卡”，发送状态由 `matrixPollOutcome` 归一化显示中文（不宣称硬件已停止）；
  - 开刻确认（`buildMatrixConfirmPrompt`）写明功率百分比与 S 值、轴参数或线距区间（综合测试卡标题与正文均注明“综合测试卡”与三部分内容）、加工顺序与标注功率速度；发送、轮询与选格写回完全复用现有矩阵流程，不新增发送路径。
  - ④ 跨页一次性跳转意图（`materialLabState.js::requestMaterialLabIntent` / `takeMaterialLabIntent`，`sessionStorage` 键 `moss_material_lab_intent` + 事件 `moss:material-lab-intent`）：从 AI 中心等处跳到材料实验室时自动选中综合测试卡并带入所选激光器类型，挂载读取一次后立即清除，绝不自动生成或自动发送。
  - ⑤ 参数编辑器“材料别名”跨两列（`.lab-box-3`），新增“条目标题（可选）”、点距字段改名“线距 / 点距 (mm)”，雕刻模式下多一个“另存为不分厚度（只刻表面）”按钮；开关与界面文案统一叫「不分厚度（只刻表面）」，厚度标签简写为「表面」（`thicknessChipLabel`），删除表面条目发送 `surface:true`，不会误删整材料。选格写回线距与遍数，表面条目矩阵写回表面条目。
- **每台机器实测材料参数表与来源标识**（2026-12-13，融合技术书 r111，纯逻辑 `src/shared/materials/machineMaterials.js` + `src/shared/engrave/workbenchParams.js`，单测 `tests/machineMaterials.test.mjs`、`tests/workbenchParams.test.mjs`）：
  - ① **材料详情两份参数展示与刻法样例图（`MaterialDetailPage.jsx` + `MaterialUseSample.jsx` + `materialSampleLook.js` + `materialHelpers.js::buildDetailPurposeRows`）**：电脑端顶部展示带材质色渐变的标题卡（材质图、名称、按真实数据的说明——有实测写「已记录「机器名」实测参数」、厚度切换与加厚度入口、「用它刻东西」主按钮；选中厚度经 `replaceState` 同步 `?thick=` 查询参数，刷新后保持选中厚度），下方两列卡片展示描边 / 涂满 / 照片 / 切断（不分厚度条目不含切断）四项，每张卡片配内联 SVG 刻法样例图（按材质深浅选深色/浅色刻痕，切断表现穿透圆洞，无材质图的用户自加材料在列表与详情均用中性板面/图层图标不冒充木纹）及真实功率、带 `mm/min` 单位的速度与来源标签；再下方两列为「试刻一小块，自动挑」与「备注、别名与删除」（浅灰中性图标）。支持可选 `embedded` 属性在双栏右栏内隐藏返回链接与外层大标题（700～920 px 宽自适应）；手机端保持单列小图列表不溢出。材料库加载中使用 `<Spinner />`、不误显报错重试文案；加载失败与空库隐藏无意义搜索框并去重重复提示；弹层顶部取消入口去重、普通行 `Tile` 统一浅灰；试刻第 1 步参数网格列/行参数与行列步进器上下单列带可见标题且材料列表不截断 8 种；精细校准页去掉“当前进度 0/6”与“没做”焦虑标签，示意图字号 ≥ 12 px；拍照读卡页选卡信息移入副标题避免窄屏竖排重叠、摆正图限宽并与推荐/保存同落首屏且有结果后顶部重选照片降为次按钮。
  - 连着且当前目标已在 `GET /api/machines` 名册里（经 `linkCheckTarget` / `findRegisteredMachine` 匹配，同时保留名册 `materials`）时，每项按真实数据展示生效的功率、速度、遍数与来源（有机器实测标「这台机器试过」，无实测标「通用推荐」；照片未单独实测但涂满有实测时标「沿用涂满实测」；借用未试过标「借用参考 · 没试过」，无参数标「没试过」）；没连机器或机器未登记时显示「连上机器后显示这台机器的实测参数」；局域网只读客户端隐藏加厚度与修改保存入口。
  - ② **配方弹层粗滑杆与保存去向（`MaterialRecipeSheet.jsx` + `RecipeSlider.jsx` + `recipeSliderLogic.js`）**：功率与速度改用约 40 px 高的粗滑杆（其余 `Range` 如照片中间调保持不变），保留原生 `<input type="range">` 与 `data-testid`；仅当存在真实机器实测或通用推荐（非借用未试过且材料库已就绪）时在轨道下方标注「推荐 XX」并在鼠标/触屏拖动时轻轻吸附（功率 ±2、速度 ±150），键盘与读屏逐格调节不受吸附影响，触屏竖滑页面锁定滚动绝不误改数值，速度超出滑杆范围时顶部大号数值照实显示，禁用或保存中不可拖。连着已登记机器时仍要求用户单选「只给这台机器」或「所有机器都用」（默认不预选，未选禁用保存按钮；选「只给这台机器」调 `POST /api/machines {action:"set_material_params", source:"manual"}` 并保留既有线距 / 照片中间调，选「所有机器都用」走原 `/api/material-lab/manage` 流程）；保存请求体不变。
  - 材料实验室点选标定格（`handleSaveBestCell`）在连着已登记机器时先弹窗询问存到「这台机器 / 通用推荐 / 两边都存」（综合测试卡默认「这台机器」，普通矩阵与线距测试默认「通用推荐」，对应 `select-cell` 的 `save_to` 与 `target`）；未连机器或未登记时保持原通用库行为。
  - ③ **工作台与画板来源标注**：`/api/ui/material-recommendation` 请求附带当前连接 `target`（图片位图另带 `purpose=photo`），工作台 `#wb-params-source` 与画板 `#draw-params-source` 显示「这台机器实测 · 月/日」或「通用推荐」；
  - 生成预览后，加工监视舱 `#wb-actual-params` 旁同步显示 `artifacts.param_source`（`#wb-actual-params-source`）与非默认 `artifacts.midtone_gamma_source`（`#wb-actual-midtone-source`）。
- **材料页固定左栏、唯一拍照读卡界面与试刻第 3 步收口（2026-12-31，界面减法大改）**：
  - **两栏材料左栏（`MaterialsPage.jsx` + `materials.css`）**：电脑与竖放平板两栏左侧采用弹性分栏——搜索框固定在上、材料列表独立滚动（`.m-mat-side-scroll`）、底部「添加一种材料 / 导入、导出材料库 / 让它刻得更准」固定在底栏可见（`.m-mat-side-foot`），20 种以上材料滚动到底部时最后一项不被底部操作遮挡。
  - **综合测试卡与拍照读卡唯一归口（`TestBurnSheet.jsx` + `CardReadPanel.jsx` + `useCardReading.js`）**：删除旧 `TestCardCard.jsx` 与 `CardReadCard.jsx`，保留 `CardReadPanel.jsx` 为唯一读卡结果与历史卡面板，完整承接历史卡 `Picker` 选卡/刷新/保存中锁定、摆正图限宽（`.m-card-read-top` 与试刻 `size="lg"` 弹层同屏展示摆正图、推荐、保存勾选与底栏保存按钮）、涂满/照片推荐与灰阶中间调、未达标提醒与恢复推荐、置信度与质量警告、5×5 深浅表悬停详情与手动改选、保存目标机器与 409 `card_machine_mismatch` 跨机确认、同时更新通用推荐、错误指引与重选照片（触屏 `capture="environment"`）。旧地址 `/settings/advanced/card` 与 `/settings/advanced/read` 自动替换跳转到 `/material-lab` 并分别打开综合测试卡第 1 步或“读以前刻过的卡”，刷新与返回不反复弹出，且绝不自动生成或发机；没有材料、材料库读取失败、未连接机器与手机端均给出明确去处且仍可读取历史卡。
  - **试刻第 3 步底栏唯一主保存按钮（`testBurnSession.js::resolveTestBurnStep2SaveAction`）**：试刻最后一步底栏只留一个蓝色主保存按钮，读卡出结果与手动选格严格互斥——读卡方式下文字写明「保存读卡推荐（涂满、照片）」等具体保存项并只提交读卡保存，手动选格方式下文字写明「保存选中的第 #N 格」并只提交选格写回，切换方式绝不混存。
  - **「让它刻得更准」唯一页面（`FineCalibrationPage.jsx`）**：唯一路由为 `/device/laser/fix`（旧地址 `/material-lab?view=fix` 与材料页入口跳转过去并携带 `mat`、`thick` 与 `from=materials`，返回按来源回到材料或雕刻机）。
- **材料配方「用上次刻的参数」回填与标题重置（2026-12-13，B 批同步修复）**：`useMaterialCell.js::applyRecent` 经纯函数 `materialLabState.js::recentWorkflowToEditorState` 消费 `/api/material-lab/recent` 返回的真实线距（`pixel_size_mm`）与阈值（`threshold`），并在套用时同步清空 `entryTitle` 与 `notes`，避免残留上一条目的标题误覆盖目标条目。
