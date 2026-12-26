# Xiaozhi/MOSS Console Prompts

Edit [latest.md](latest.md) for both the console prompt and the knowledge-base text. Use Git history to inspect previous versions.

For the minimal user startup path, see [docs/user/quick-start.md](../../user/quick-start.md). For developer safety rules before editing high-risk tools, see [docs/developer/safety.md](../../developer/safety.md).

## Maintenance Rules

1. Keep Xiaozhi console prompts within **2000 total characters** by default (spaces, punctuation, and newlines count; measure the paste-ready body in Unicode code points, for example `node -e "process.stdout.write(String([...require('fs').readFileSync(0,'utf8')].length))" < body.txt`), unless the user gives a different current limit.
2. Keep knowledge-base text within **200 total characters** by default under the same counting rule, and aligned with the single configured Xiaozhi knowledge-base destination; do not split guidance across multiple Xiaozhi knowledge bases. Put long SOPs, material tables, and troubleshooting in `docs/laser/` or the feature glossary, not in the 200-character knowledge-base field.
3. Do not store real MCP tokens, device IPs, serial ports, Wi-Fi passwords, camera credentials, WebUI passwords, or private runtime paths in prompt files.
