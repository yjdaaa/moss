<p align="center">
  <img src="./assets/moss-banner.png" width="960" alt="MOSS AI Laser CNC and Voice Hub Banner">
</p>

<h1 align="center">MOSS</h1>

<p align="center">Pure-Rust FluidNC/GRBL laser CNC host and built-in Xiaozhi AI voice hub across Windows, macOS, and Android.</p>

<p align="center">
  <a href="./README.md">English</a> | <a href="./README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.95%2B-3776AB?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.95+"> <img src="https://img.shields.io/badge/Tauri-2.0-3776AB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri 2.0"> <img src="https://img.shields.io/badge/Hardware-FluidNC%20%7C%20GRBL-0F766E?style=flat-square" alt="Hardware: FluidNC | GRBL"> <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Android-4B5563?style=flat-square" alt="Platform: Windows | macOS | Android"> <a href="https://github.com/yjdaaa/moss/releases/latest"><img src="https://img.shields.io/badge/Release-v0.6.0-F59E0B?style=flat-square" alt="Release: v0.6.0"></a> <a href="./LICENSE"><img src="https://img.shields.io/badge/License-MIT-22C55E?style=flat-square" alt="License: MIT"></a> <a href="./docs/README.md"><img src="https://img.shields.io/badge/Docs-Reference-4F46E5?style=flat-square" alt="Documentation"></a>
</p>

MOSS combines SVG/DXF/vector/raster G-code generation, a Three.js 3D machine digital twin, an Excalidraw creative drawpad, serial/Telnet/SD-card job execution for FluidNC and GRBL controllers, and a built-in Xiaozhi AI voice and MCP hub in a single Rust workspace. Toolpath generation is strictly isolated from hardware I/O, and every physical motion, laser firing, smart-home command, or local CLI agent run passes explicit preflight checks and user approval gates.

## Highlights

| Capability | Why it matters |
| --- | --- |
| Pure-Rust CAM & Vector Engine | Computes welded multiline text, framed engrave-then-cut nameplates, native SVG (`<use>`/`<symbol>`) and DXF (`$INSUNITS`) paths, LightBurn-aligned fill/kerf/tab/overscan options, and planner-based cycle-time estimates in `laser-core` without touching serial or network ports. |
| Hardware-Backed FluidNC & GRBL Loop | Reads live controller capabilities (`$$`, `$I`, FluidNC `$CD` YAML travel, soft limits, and `$30` spindle scaling), streams via adaptive `Bf:` character-counting flow control (up to `1024B`), verifies HashFS SHA-256 on SD uploads, and supports device-verified `Hold:0\|Ln:K` job resume. |
| Multi-Layer Physical Safety Gates | Re-verifies on-disk G-code SHA-256 at confirmation and again after controller preflight, routes `0x18` software reset over a dedicated real-time lane across all shutdown paths, blocks PVC in the backend, requires confirmation for unknown plastics, and checks soft-limit bounds. |
| Built-in Xiaozhi Voice & Memory Hub | Connects ESP32 Xiaozhi devices directly to `moss-voice-server` (`OTA :8003` / `WS :8000`) or bridges up to 4 official MCP endpoints, combining `TurnGate` anti-preemption, `ContextHost` long-term memory, custom `MultiNet7` wake words, full-screen theme `assets.bin` packing, dynamic Chinese glyph push, and one-click USB NVS Wi-Fi provisioning. |
| Flexible Cloud, GPU & Offline Voice | Supports multi-provider cloud profiles (OpenAI-compatible LLM/VLM, Doubao streaming ASR/TTS, DashScope/Qwen streaming TTS and cloning, free Edge TTS fallback), local/LAN GPU streaming voice cloning (`GPT-SoVITS`, `IndexTTS`), and SHA-256-verified offline models (`moss-voice-local`, `speech.cpp` Qwen3-TTS, `audio.cpp` zero-shot cloning). |
| Unified Workbench, Drawpad & Guards | Pairs `/` (live Jog/origin panel, real-time power/speed overrides, global job capsule), `/draw` (1:1 SVG/DXF import, camera reference underlay), `/twin`, and `/material-lab` with default-off privacy gates for Home Assistant (`moss-home`), sandboxed `Claude Code` / `Codex` runs (`moss-agent`), speaker hints, and per-action desktop approvals. |

## Architecture

```text
+-------------------------------------------------------------------------------------+
| React 18 + Vite 6 Frontend  (/ | /draw | /twin | /material-lab | /voice | /camera)  |
+------------------------------+-------------------------------+----------------------+
                               | HTTP JSON (/api/*, /v1/*)     | Tauri IPC (main ACL)
                               v                               v
+-------------------------------------------------------------------------------------+
| Application Shells:  apps/desktop (Tauri 2: Win/macOS/Android)  |  apps/moss-host   |
|   +-- laser-host (startup, in-process HostBackend, Official MCP WS, external MCP)   |
|   +-- moss-voice-host (voice hub, ContextHost) | moss-agent | moss-home | JobHandle |
+-------------+------------------------------+------------------------------+---------+
              |                              |                              |
              v                              v                              v
+---------------------------+  +---------------------------+  +-----------------------+
| laser-api                 |  | laser-mcp & laser-runtime |  | moss-voice-server     |
| HTTP/1.1 routes & auth    |<-| MCP JSON-RPC + ToolCatalog|<-| Xiaozhi WS :8000 / OTA|
| workflow + ApprovalService|  | SQLite WAL + OS secrets   |  | TurnGate + display/USB|
+------+-------------+------+  +-------------+-------------+  +-----------+-----------+
       |             |                       |                            |
       v             +-----------+-----------+                            v
+---------------------------+    |                            +-----------------------+
| laser-core                |    v                            | moss-voice-providers  |
| SVG / DXF / text / raster |  +---------------------------+  | Cloud / LAN GPU clone |
| G-code & time (no HW I/O) |  | laser-device              |  | speech.cpp / audio.cpp|
+---------------------------+  | $$ / $CD probe + Bf: flow |  | moss-voice-local (GPL)|
                               | SHA-256 + 0x18 reset lane |  +-----------+-----------+
                               +-------------+-------------+              |
                                             | Serial / Telnet / SD       | WS / USB
                                             v                            v
                               +---------------------------+  +-----------------------+
                               | FluidNC / GRBL Controller |  | ESP32 Xiaozhi Device  |
                               +---------------------------+  +-----------------------+
```

Crate dependencies flow strictly downward (`scripts/check-crate-layers.mjs`), and laser crates and voice crates never depend on each other directly. `laser-core` computes toolpaths without touching hardware ports; MCP tools and voice-driven actions dispatch in-process through `HostBackend` to `ApiService::dispatch_json`, sharing identical SHA-256 verification, material safety checks, and transactional SQLite approval records. Note that `0x18` is a real-time software reset byte and never replaces a physical emergency-stop switch on the machine.

## Usage Example

Generate an outline toolpath preview from vector text without touching hardware, then dispatch it through the confirmation send gate:

```bash
# 1. Generate a vector text preview (writes G-code and freezes SHA-256; never touches hardware)
curl -X POST http://127.0.0.1:9666/api/workflow \
  -H "Content-Type: application/json" \
  -d '{"action":"preview","source_type":"text","text":"MOSS","text_fill":"outline","material":"basswood","thickness_mm":3}'

# Expected response fields (inside {"success":true,"result":{...}}):
# {"workflow_id":"wf-...","status":"preview_ready","gcode_sha256":"<64-hex-sha256>"}

# 2. Confirm and dispatch through the hardware gate (rejects if unconfirmed or on-disk file changed)
curl -X POST http://127.0.0.1:9666/api/workflow \
  -H "Content-Type: application/json" \
  -d '{"action":"confirm_send","workflow_id":"wf-...","confirmed":true}'
```

`JobWorker` streams G-code only after controller handshake (`$$` with `$32=1`, `$30` spindle scaling, `Idle` state with clear fault/door/E-stop pins) and a second on-disk SHA-256 check against the confirmed snapshot.

## Quick Install

### Option A: Prebuilt Installers (Recommended for Users)

Download the latest release from [GitHub Releases](https://github.com/yjdaaa/moss/releases/latest) and verify checksums against `SHA256SUMS.txt`:

- **Windows 10/11 (x64)**: `MOSS_<version>_x64-lite-setup.exe` (NSIS installer with custom install directory and automatic WebView2 bootstrap) or `MOSS_<version>_windows_x64_portable.exe`
- **macOS 11.0+ (Apple Silicon & Intel)**: `MOSS_<version>_macos_universal.dmg`
- **Android (arm64)**: `MOSS_<version>_android_aarch64.apk`

Runtime data (`moss.sqlite`, `settings.json`, `uploads/`, `models/`) is stored in the OS user data directory (`%APPDATA%\moss` on Windows, `~/Library/Application Support/moss` on macOS, `$XDG_DATA_HOME/moss` or `~/.local/share/moss` on Linux) rather than the application folder.

### Option B: Build from Source

Prerequisites:

- **Rust** `1.95+` workspace MSRV (`1.98+` `rustup` stable toolchain recommended)
- **Node.js** `20+` and `npm`
- **Platform SDKs**: WebView2 on Windows, Xcode Command Line Tools on macOS (`11.0+`), and Android SDK / NDK + JDK 17 when building the Android APK
- **CMake** `3.x` for desktop builds: the built-in voice pipeline compiles official `libopus` from source (`winget install Kitware.CMake` / `brew install cmake`; on Windows, Visual Studio's bundled CMake is detected automatically by the desktop scripts)

```bash
git clone https://github.com/yjdaaa/moss.git
cd moss
cd frontend && npm ci && cd ..
```

## Quick Start

### 1. Run Desktop Application (Hot-Reload Development)

```powershell
# Windows: starts Vite (127.0.0.1:5177) and the debug desktop shell with Voice Center enabled
powershell -File scripts/dev-desktop.ps1
```

```bash
# Cross-platform Tauri dev entry
cd apps/desktop/src-tauri
cargo tauri dev
```

### 2. Sync Local Release Desktop Binary

```powershell
# Windows: builds release moss-desktop.exe and syncs an existing local installation without repacking NSIS
powershell -File scripts/quick-update-desktop.ps1
```

```bash
# macOS: builds release binary and syncs /Applications/MOSS.app without repacking DMG
bash scripts/quick-update-desktop.sh
```

### 3. Run Standalone Headless Host

```bash
# Serves Web UI, HTTP API, and Official Xiaozhi MCP bridge (default 127.0.0.1:9666, auto-fallback on port conflict)
cargo run -p moss-host -- serve
```

### 4. Build Release Installers

```powershell
# Windows: standard NSIS installer (without unaudited offline-voice sidecar)
cd frontend; npm run build; cd ..\apps\desktop\src-tauri; cargo tauri build
```

```bash
# macOS: universal .app and .dmg bundle (ordinary package without moss-voice-local sidecar by default)
bash scripts/build-macos-installer.sh --without-voice-sidecar

# Android: aarch64 release APK (requires gen/android/keystore.properties for release signing)
cd apps/desktop/src-tauri
cargo tauri android build --target aarch64 --apk
```

## Interface Overview

![MOSS Interface Overview: CNC Workbench, 3D Digital Twin, Creative Drawpad, and Built-in Xiaozhi Voice Center](./assets/moss-interface-overview.png)

Live desktop views across the CNC Workbench (`/`), Three.js 3D Digital Twin (`/twin`), Excalidraw and SVG/DXF Creative Drawpad (`/draw`), and Built-in Xiaozhi Voice Center (`/voice`).

## Verification

Use the unified verification runner `scripts/verify.mjs` from the repository root, or invoke individual test suites directly:

```bash
# Iteration check: crate-layer & repo-hygiene gates, rustfmt on touched files, affected clippy + unit tests
node scripts/verify.mjs --affected --fmt-write

# Pre-commit finish check: full workspace clippy/tests, frontend lint/tests/build, and path-triggered browser/E2E suites
# (Rust and frontend lanes run in parallel; Rust tests use cargo-nextest when installed, MOSS_VERIFY_NEXTEST=0 falls back to cargo test)
node scripts/verify.mjs --finish --no-update

# Direct workspace, offline-voice helper, Playwright browser, and loopback FakeGrbl E2E suites
cargo test --workspace
cargo test --manifest-path apps/moss-voice-local/Cargo.toml
cd frontend && npm run lint && npm test && npm run test:browser && npm run build && cd ..
node scripts/test_e2e.mjs
```

## Documentation

Full user and developer documentation is indexed in [`docs/README.md`](./docs/README.md):

| Topic | What it covers | Link |
| --- | --- | --- |
| User Quick Start | Desktop and headless startup, `.env` priority, LAN phone pairing, Jog/framing, and safe first engrave | [docs/user/quick-start.md](./docs/user/quick-start.md) |
| Hardware Acceptance | Six-stage verification checklist from single PC to ESP32 + FluidNC hardware | [docs/integration/moss-hardware-acceptance-plan.md](./docs/integration/moss-hardware-acceptance-plan.md) |
| Architecture Overview | Process entry points, 6-layer crate boundaries, in-process MCP bridge, and shutdown/reset paths | [docs/developer/architecture.md](./docs/developer/architecture.md) |
| Safety Gates & Preflight | Dual SHA-256 checks, material rules, spindle scaling, `0x18` reset lane, and desktop approval ACLs | [docs/developer/safety.md](./docs/developer/safety.md) |
| Built-in Voice Spec | Native Xiaozhi protocol server, cloud/GPU/offline providers, `ContextHost` memory, and privacy boundaries | [docs/integration/moss-native-voice-spec.md](./docs/integration/moss-native-voice-spec.md) |
| Web API & Tauri Contracts | `/api/*` and `/v1/*` HTTP routes, Tauri desktop commands, error codes, and Bearer pairing auth | [docs/developer/api-contracts.md](./docs/developer/api-contracts.md) |
| Frontend Behavior | Workbench, Drawpad, 3D Twin, Material Lab, status vocabulary, and approval card contracts | [docs/developer/frontend-behavior.md](./docs/developer/frontend-behavior.md) |
| Database Schema | `<RuntimeRoot>/moss.sqlite` WAL schema v25, migrations, unified AI registry tables, approvals, and material library JSON format | [docs/developer/db-schema.md](./docs/developer/db-schema.md) |
| Laser & FluidNC Setup | Controller YAML settings, HashFS SD offline workflow, and ESP32 network commands | [docs/laser/README.md](./docs/laser/README.md) |
| Packaging & Standards | Windows NSIS, macOS `.dmg`, Android APK, `ToolCatalog` registration, and development rules | [docs/developer/packaging-install.md](./docs/developer/packaging-install.md) |

## Contributing & Security

- Contribution environment and workflow rules: [`CONTRIBUTING.md`](./CONTRIBUTING.md) and [`docs/developer/standards.md`](./docs/developer/standards.md)
- Vulnerability and safety-bypass reporting policy (do not open public issues for credential or hardware-gate bugs): [`SECURITY.md`](./SECURITY.md)
- Release history and third-party notices: [`CHANGELOG.md`](./CHANGELOG.md) and [`THIRD_PARTY_NOTICES.md`](./THIRD_PARTY_NOTICES.md)

## License

The main MOSS workspace is licensed under the [MIT License](./LICENSE).

The optional offline voice helper in [`apps/moss-voice-local`](./apps/moss-voice-local/README.md) is an independent Cargo workspace licensed under [GPL-3.0-or-later](./apps/moss-voice-local/COPYING). MOSS communicates with it strictly over standard I/O frames (`crates/moss-voice-local-proto`, MIT) without linking its code into the main workspace.
