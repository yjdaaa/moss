// GitHub Actions 失败标注：运行日志要登录才能看，标注在运行页面和公开接口里直接可见。
// 默认导出是 node:test 报告器，只输出失败项，与 tap 报告器一起用：
//   node --test --test-reporter=tap --test-reporter-destination=stdout \
//     --test-reporter=<本文件> --test-reporter-destination=stdout <测试文件...>
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** 保留输出开头 3000 字，断言信息在那里。 */
export function githubErrorAnnotation(file, title, output) {
  const escape = (text) => text.replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
  const property = (text) => escape(text).replace(/:/g, "%3A").replace(/,/g, "%2C");
  return `::error file=${property(file)},title=${property(title)}::${escape(output.trim().slice(0, 3000) || title)}`;
}

export default async function* reporter(source) {
  for await (const { type, data } of source) {
    const error = data?.details?.error;
    // 外层用例只因子用例失败时不重复标注
    if (type !== "test:fail" || error?.failureType === "subtestsFailed") continue;
    const cause = error?.cause;
    const file = data.file ? relative(REPO_ROOT, data.file).replaceAll("\\", "/") : "";
    yield `${githubErrorAnnotation(file, data.name, String(cause?.stack ?? cause ?? error?.message ?? ""))}\n`;
  }
}
