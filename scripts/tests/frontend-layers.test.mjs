// 前端单向引用层级门禁测试：真实仓库零违规，纯函数覆盖分层分类、ESM 导入解析、三类禁止方向、gallery 豁免与白名单自动收敛。
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  buildAllowlist,
  checkFrontendLayers,
  classifyFrontendLayer,
  evaluateEdgeViolation,
  extractModuleSpecifiers,
  isFrontendSourceFile,
  resolveFrontendImport,
} from "../check-frontend-layers.mjs";

function makeMemoryCheck(fileMap, allowlist = { schema_version: 1, entries: [] }) {
  return checkFrontendLayers({
    files: Object.keys(fileMap),
    allowlist,
    readFile: (relPath) => fileMap[relPath] ?? null,
  });
}

test("当前仓库通过前端单向引用层级检查且既有反向引用白名单已清零", () => {
  const res = checkFrontendLayers();
  assert.deepEqual(res.violations, []);
  assert.equal(res.allowed.length, 0, "全前端反向引用待清白名单应保持 0 条");
  assert.ok(res.stats.scannedFiles > 200, "应扫描全部 frontend/src JS/JSX 文件");
});

test("分层分类覆盖 app、features/<name>、shared、legacy 与 gallery 豁免", () => {
  assert.deepEqual(classifyFrontendLayer("frontend/src/main.jsx"), { layer: "app" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/app/AppShell.jsx"), { layer: "app" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/pages/HomePage.jsx"), { layer: "app" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/features/draw/DrawCanvas.jsx"), { layer: "feature", feature: "draw" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/features/voice/voiceLeave.js"), { layer: "feature", feature: "voice" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/shared/utils.js"), { layer: "shared" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/ui/Button.jsx"), { layer: "shared" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/api/client.js"), { layer: "shared" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/voiceState/sections.js"), { layer: "shared" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/ui/gallery/GalleryApp.jsx"), { layer: "gallery", exempt: true });
  assert.deepEqual(classifyFrontendLayer("frontend/src/authSession.js"), { layer: "legacy-root" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/components/AppDialog.jsx"), { layer: "legacy-components" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/components/ui/Button.jsx"), { layer: "legacy-components" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/mystery/foo.js"), { layer: "unknown", topDir: "mystery" });
  assert.deepEqual(classifyFrontendLayer("frontend/src/features/stray.js"), { layer: "feature-root" });
  assert.equal(classifyFrontendLayer("scripts/verify.mjs"), null);
});

test("静态解析覆盖 import / export from / 动态 import()，忽略注释、字符串、正则与 JSX 撇号", () => {
  const sample = `
    // import fake1 from "../features/b/fake1.js";
    /* export * from "../pages/Fake.jsx"; */
    import React, {
      useState,
    } from "react";
    import "./sideEffect.js";
    import foo from "../shared/foo.js";
    export { bar as baz } from "../api/client.js";
    export * from "../ui/index.js";
    export * as ns from "/src/state/store.js";
    const fakeStr = "import x from '../pages/HomePage.jsx'";
    const fakeTpl = \`import y from '../features/voice/x.js'\`;
    const re = /['"]/g;
    const obj = { import: () => {} };
    obj.import("../pages/NotADynamicImport.jsx");
    const url = import.meta.url;
    export function Comp() {
      const lazy = () => import("../features/camera/lazy.js");
      return <p>Don't break parser {lazy}</p>;
    }
  `;
  const specs = extractModuleSpecifiers(sample).map((s) => s.specifier);
  assert.deepEqual(specs, [
    "react",
    "./sideEffect.js",
    "../shared/foo.js",
    "../api/client.js",
    "../ui/index.js",
    "/src/state/store.js",
    "../features/camera/lazy.js",
  ]);
});

test("路径解析处理相对路径、/src/ 与扩展名补全，忽略第三方包与静态资产", () => {
  const existing = new Set([
    "frontend/src/shared/util.js",
    "frontend/src/ui/index.js",
    "frontend/src/pages/HomePage.jsx",
  ]);
  assert.equal(
    resolveFrontendImport("frontend/src/features/draw/a.js", "../../shared/util", existing),
    "frontend/src/shared/util.js",
  );
  assert.equal(
    resolveFrontendImport("frontend/src/features/draw/a.js", "../../ui", existing),
    "frontend/src/ui/index.js",
  );
  assert.equal(
    resolveFrontendImport("frontend/src/features/draw/a.js", "/src/pages/HomePage.jsx?raw", existing),
    "frontend/src/pages/HomePage.jsx",
  );
  assert.equal(resolveFrontendImport("frontend/src/features/draw/a.js", "react", existing), null);
  assert.equal(resolveFrontendImport("frontend/src/features/draw/a.js", "./style.css", existing), null);
  assert.equal(resolveFrontendImport("frontend/src/features/draw/a.js", "../../../package.json", existing), null);
});

test("拦截三类禁止方向：features/a -> features/b、shared -> features/app、features -> app", () => {
  assert.equal(
    evaluateEdgeViolation("frontend/src/features/a/x.js", "frontend/src/features/b/y.js")?.rule,
    "cross-feature",
  );
  assert.equal(
    evaluateEdgeViolation("frontend/src/shared/x.js", "frontend/src/features/draw/y.js")?.rule,
    "shared-upward",
  );
  assert.equal(
    evaluateEdgeViolation("frontend/src/api/x.js", "frontend/src/pages/HomePage.jsx")?.rule,
    "shared-upward",
  );
  assert.equal(
    evaluateEdgeViolation("frontend/src/features/draw/x.js", "frontend/src/app/AppShell.jsx")?.rule,
    "feature-to-app",
  );
  assert.equal(
    evaluateEdgeViolation("frontend/src/features/draw/x.js", "frontend/src/main.jsx")?.rule,
    "feature-to-app",
  );

  const res = makeMemoryCheck({
    "frontend/src/features/a/index.js": `import { b } from "../b/index.js";\nimport { Home } from "../../pages/HomePage.jsx";\n`,
    "frontend/src/features/b/index.js": `export const b = 1;\n`,
    "frontend/src/shared/helper.js": `export { b } from "../features/b/index.js";\nexport const loadApp = () => import("../app/AppShell.jsx");\n`,
    "frontend/src/pages/HomePage.jsx": `export function Home() {}\n`,
    "frontend/src/app/AppShell.jsx": `export function AppShell() {}\n`,
  });
  const rules = res.violations.map((v) => `${v.rule}:${v.from}->${v.to}`).sort();
  assert.deepEqual(rules, [
    "cross-feature:frontend/src/features/a/index.js->frontend/src/features/b/index.js",
    "feature-to-app:frontend/src/features/a/index.js->frontend/src/pages/HomePage.jsx",
    "shared-upward:frontend/src/shared/helper.js->frontend/src/app/AppShell.jsx",
    "shared-upward:frontend/src/shared/helper.js->frontend/src/features/b/index.js",
  ]);
});

test("允许正向单向引用、同层互引与 ui/gallery 豁免，禁止在顶层或已废弃 components/ 放回文件", () => {
  const res = makeMemoryCheck({
    "frontend/src/main.jsx": `import { AppShell } from "./app/AppShell.jsx";\n`,
    "frontend/src/app/AppShell.jsx": `import { Draw } from "../features/draw/Draw.jsx";\nimport { Button } from "../ui/Button.jsx";\n`,
    "frontend/src/features/draw/Draw.jsx": `import { fmt } from "./fmt.js";\nimport { Button } from "../../ui/Button.jsx";\n`,
    "frontend/src/features/draw/fmt.js": `export const fmt = () => "";\n`,
    "frontend/src/ui/Button.jsx": `import { auth } from "../shared/api/authSession.js";\nimport { trap } from "./useModalFocusTrap.js";\nexport const Button = () => [auth, trap];\n`,
    "frontend/src/shared/api/authSession.js": `export const auth = {};\n`,
    "frontend/src/ui/useModalFocusTrap.js": `export const trap = () => {};\n`,
    // ui/gallery 样张页引用 features 与 app 必须豁免
    "frontend/src/ui/gallery/GalleryApp.jsx": `import { Draw } from "../../features/draw/Draw.jsx";\nimport { AppShell } from "../../app/AppShell.jsx";\n`,
  });
  assert.deepEqual(res.violations, []);

  // 已清空的 frontend/src/ 顶层散文件与 frontend/src/components/ 严禁回流
  const legacyRes = makeMemoryCheck({
    "frontend/src/strayUtil.js": `export const x = 1;\n`,
    "frontend/src/components/OldModal.jsx": `export const OldModal = () => null;\n`,
  });
  assert.equal(legacyRes.violations.length, 2);
  assert.ok(legacyRes.violations.every((v) => v.rule === "legacy-placement"));
});

test("白名单自动收敛：既有反向引用放行，消除后过期白名单条目必报错提醒清理", () => {
  const allowlist = {
    schema_version: 1,
    entries: [
      {
        from: "frontend/src/features/settings/SettingsHome.jsx",
        to: "frontend/src/features/voice/voiceLeave.js",
        rule: "cross-feature",
        reason: "既有待清项",
      },
    ],
  };

  // 既有违规在白名单内 -> 通过
  const withLegacyEdge = makeMemoryCheck(
    {
      "frontend/src/features/settings/SettingsHome.jsx": `import { leave } from "../voice/voiceLeave.js";\n`,
      "frontend/src/features/voice/voiceLeave.js": `export const leave = () => {};\n`,
    },
    allowlist,
  );
  assert.deepEqual(withLegacyEdge.violations, []);
  assert.equal(withLegacyEdge.allowed.length, 1);

  // 清理掉该反向引用后，白名单里残留的过期条目必须报错提醒删除
  const cleanedEdge = makeMemoryCheck(
    {
      "frontend/src/features/settings/SettingsHome.jsx": `export const SettingsHome = () => null;\n`,
      "frontend/src/features/voice/voiceLeave.js": `export const leave = () => {};\n`,
    },
    allowlist,
  );
  assert.equal(cleanedEdge.violations.length, 1);
  assert.equal(cleanedEdge.violations[0].rule, "stale-allowlist");
  assert.match(cleanedEdge.violations[0].reason, /已不存在/);
});

test("拒绝未知前端顶层目录、features 根散文件与重复白名单条目，并支持临时目录 buildAllowlist", (t) => {
  const badDirs = makeMemoryCheck(
    {
      "frontend/src/rogue/foo.js": `export const x = 1;\n`,
      "frontend/src/features/stray.js": `export const y = 2;\n`,
    },
    {
      schema_version: 1,
      entries: [
        { from: "frontend/src/a.js", to: "frontend/src/b.js" },
        { from: "frontend/src/a.js", to: "frontend/src/b.js" },
      ],
    },
  );
  const ruleSet = new Set(badDirs.violations.map((v) => v.rule));
  assert.ok(ruleSet.has("unknown-layer"));
  assert.ok(ruleSet.has("duplicate-allowlist"));
  assert.ok(ruleSet.has("stale-allowlist"));

  const tmpRoot = mkdtempSync(join(tmpdir(), "moss-fe-layers-"));
  t.after(() => rmSync(tmpRoot, { recursive: true, force: true }));
  mkdirSync(join(tmpRoot, "frontend", "src", "features", "alpha"), { recursive: true });
  mkdirSync(join(tmpRoot, "frontend", "src", "features", "beta"), { recursive: true });
  writeFileSync(
    join(tmpRoot, "frontend", "src", "features", "alpha", "a.js"),
    `import { b } from "../beta/b.js";\n`,
    "utf8",
  );
  writeFileSync(join(tmpRoot, "frontend", "src", "features", "beta", "b.js"), `export const b = 1;\n`, "utf8");

  const built = buildAllowlist({
    root: tmpRoot,
    existingAllowlist: {
      entries: [
        {
          from: "frontend/src/features/alpha/a.js",
          to: "frontend/src/features/beta/b.js",
          rule: "cross-feature",
          reason: "保留原说明",
        },
      ],
    },
  });
  assert.equal(built.entries.length, 1);
  assert.equal(built.entries[0].reason, "保留原说明");
});

test("覆盖 4 类加固缺口：mjs/cjs/ts/tsx（跳过 .d.ts）、components/ui 永久禁用、反引号动态导入、禁止非 gallery 引用 ui/gallery", () => {
  // 1. 源码后缀扫描范围：含 .js/.jsx/.mjs/.cjs/.ts/.tsx，跳过 .d.ts
  for (const ext of ["a.js", "a.jsx", "a.mjs", "a.cjs", "a.ts", "a.tsx"]) {
    assert.equal(isFrontendSourceFile(`frontend/src/shared/${ext}`), true, ext);
  }
  assert.equal(isFrontendSourceFile("frontend/src/shared/types.d.ts"), false);
  assert.equal(isFrontendSourceFile("frontend/src/shared/types.d.mts"), false);
  assert.equal(isFrontendSourceFile("frontend/src/styles/app.css"), false);

  const extRes = makeMemoryCheck({
    "frontend/src/features/a/mod.mjs": `import { x } from "../b/mod.ts";\nexport const a = x;\n`,
    "frontend/src/features/b/mod.ts": `export const x = 1;\n`,
    "frontend/src/shared/helper.tsx": `export type { Foo } from "../features/b/mod";\n`,
    "frontend/src/features/c/legacy.cjs": `import { Home } from "../../pages/HomePage.jsx";\n`,
    "frontend/src/pages/HomePage.jsx": `export const Home = () => null;\n`,
    // .d.ts 类型声明文件不计入受检源码
    "frontend/src/shared/ambient.d.ts": `import { Home } from "../pages/HomePage.jsx";\n`,
  });
  const extRules = extRes.violations.map((v) => `${v.rule}:${v.from}->${v.to}`).sort();
  assert.deepEqual(extRules, [
    "cross-feature:frontend/src/features/a/mod.mjs->frontend/src/features/b/mod.ts",
    "feature-to-app:frontend/src/features/c/legacy.cjs->frontend/src/pages/HomePage.jsx",
    "shared-upward:frontend/src/shared/helper.tsx->frontend/src/features/b/mod.ts",
  ]);

  // 2. components/ui/** 统一归入 legacy-components，禁止放回文件
  const compUiRes = makeMemoryCheck({
    "frontend/src/components/ui/Button.jsx": `export const Button = () => null;\n`,
  });
  assert.equal(compUiRes.violations.length, 1);
  assert.equal(compUiRes.violations[0].rule, "legacy-placement");

  // 3. 动态 import(`...`) 无插值模板字面量识别，同时不误判带插值/标签模板与字符串内伪 import
  const tplSpecs = extractModuleSpecifiers(`
    const a = () => import(\`../b/lazy.js\`);
    const b = () => import(\`../../pages/HomePage.jsx\`, { with: {} });
    const c = () => import(\`../b/\${name}.js\`);
    const d = () => import(tag\`../b/tagged.js\`);
    const fake = \`import x from '../b/fake.js'\`;
  `).map((s) => s.specifier);
  assert.deepEqual(tplSpecs, ["../b/lazy.js", "../../pages/HomePage.jsx"]);

  const tplRes = makeMemoryCheck({
    "frontend/src/features/a/a.js": `export const load = () => import(\`../b/b.js\`);\n`,
    "frontend/src/features/b/b.js": `export const b = 1;\n`,
  });
  assert.equal(tplRes.violations.length, 1);
  assert.equal(tplRes.violations[0].rule, "cross-feature");

  // 4. 封堵借 ui/gallery/** 中转绕过：非 gallery 禁止引用 gallery，gallery 内部互引与向外引用仍豁免
  const galleryRes = makeMemoryCheck({
    "frontend/src/shared/sneaky.js": `import { G } from "../ui/gallery/GalleryApp.jsx";\nexport { G };\n`,
    "frontend/src/features/draw/sneaky.js": `export const load = () => import(\`../../ui/gallery/GalleryApp.jsx\`);\n`,
    "frontend/src/app/AppShell.jsx": `import { G } from "../ui/gallery/GalleryApp.jsx";\nexport const A = G;\n`,
    "frontend/src/ui/gallery/GalleryApp.jsx": `import { Demo } from "./Demo.jsx";\nimport { Draw } from "../../features/draw/Draw.jsx";\nexport const G = [Demo, Draw];\n`,
    "frontend/src/ui/gallery/Demo.jsx": `export const Demo = () => null;\n`,
    "frontend/src/features/draw/Draw.jsx": `export const Draw = () => null;\n`,
  });
  const galleryRules = galleryRes.violations.map((v) => `${v.rule}:${v.from}->${v.to}`).sort();
  assert.deepEqual(galleryRules, [
    "import-gallery:frontend/src/app/AppShell.jsx->frontend/src/ui/gallery/GalleryApp.jsx",
    "import-gallery:frontend/src/features/draw/sneaky.js->frontend/src/ui/gallery/GalleryApp.jsx",
    "import-gallery:frontend/src/shared/sneaky.js->frontend/src/ui/gallery/GalleryApp.jsx",
  ]);
});
