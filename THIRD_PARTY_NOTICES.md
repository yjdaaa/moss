# 第三方源码声明（Third-Party Notices）

MOSS 内置语音服务（见 `docs/integration/moss-native-voice-spec.md`）借用或移植了下列开源项目的源码或实现思路。按各项目许可证要求，在此保留原版权声明与许可文本。

- 借用代码的源文件，会在文件头部注明“来源项目 / 提交号 / 原文件路径”。
- 只参考行为、按其行为重写的模块，在模块文档注释中注明参考来源。
- 通过 Cargo 依赖引入的库（如 `sherpa-onnx`、`rmcp`、`opus2`；含用于 EdgeTTS MP3 解码的纯 Rust 无 C 依赖库 [`nanomp3`](https://github.com/robbie01/nanomp3) / `nanomp3-core` `0.2.0`，许可证 `MIT OR Apache-2.0`，Copyright Robert B. Langer，移植自 CC0-1.0 的 `minimp3`）许可证由各自的 crate 携带，可用 `cargo metadata` 或 `cargo about` 列出。激光刀路的多边形并集、求差与内缩外扩使用纯 Rust 库 [`i_overlay`](https://github.com/iShape-Rust/iOverlay) `9.5.0`（`MIT OR Apache-2.0`），它带入同一作者的 [`i_float`](https://github.com/iShape-Rust/iFloat) `5.1.0`、[`i_shape`](https://github.com/iShape-Rust/i_shape) `5.0.0`、[`i_tree`](https://github.com/iShape-Rust/iTree) `0.20.0`、[`i_key_sort`](https://github.com/iShape-Rust/iKeySort) `0.12.0`（均为 `MIT`），Copyright iShape-Rust / Nail Sharipov；以 Cargo 依赖引入，未修改源码。

## 调试照片校验

命令行摄像头测试用 [jpeg-js](https://github.com/jpeg-js/jpeg-js) 0.4.4 在内存中解码 JPEG，仅作开发依赖。BSD-3-Clause，Copyright (c) 2014, Eugene Ware。许可全文随 npm 包附于 `jpeg-js/LICENSE`。

## 随包前端字体（UI-03）

Geist Mono 来自官方 [vercel/geist-font](https://github.com/vercel/geist-font)，固定提交 `10dc7658f13c38a474cde201bb09a4617267545b`。Copyright 2024 The Geist Project Authors；SIL Open Font License 1.1。未修改的 WOFF2、完整 `OFL.txt` 与来源/哈希说明位于 `frontend/public/fonts/`，随前端构建进入 Windows、Android 与 HTTP 宿主资源。字体不从外部 CDN 加载，界面正文与中文使用系统字体。

创作画板自托管字体来自既有 npm 依赖 `@excalidraw/excalidraw`（`0.18.1`，MIT）内置的 `dist/prod/fonts/`，在 Vite 生产构建阶段按原样输出到 `dist/assets/excalidraw-fonts/`（连同完整 `OFL.txt` 许可文本，不向 `https://esm.sh` 外链请求）；逐一核对 `.woff2` 内嵌 SFNT `name` 表与上游仓库许可如下：

| 字体 | 版本与版权 | 许可证 | 上游来源 |
| --- | --- | --- | --- |
| Xiaolai（小赖字体 / `Xiaolai SC`，Excalifont 中文手写回退） | v3.11（2020-12-04），Copyright © 2020 LXGW（基于 SetoFont 补字） | SIL Open Font License 1.1 | <https://github.com/lxgw/kose-font> |
| Excalifont（画板默认拉丁手写体） | v1.000，Copyright (c) 2024 by Excalidraw | SIL Open Font License 1.1 | <https://github.com/excalidraw/excalifont> |
| Nunito | v3.602，Copyright 2014 The Nunito Project Authors | SIL Open Font License 1.1 | <https://github.com/googlefonts/nunito> |
| Cascadia Code | v2005.150，Copyright © 2020 Microsoft Corporation（Saja Typeworks / Aaron Bell） | SIL Open Font License 1.1（完整 OFL 1.1 文本嵌入 `.woff2`） | <https://github.com/microsoft/cascadia-code> |
| Lilita One | v1.002，Copyright (c) 2011 Juan Montoreano，保留字体名 "Lilita One" | SIL Open Font License 1.1 | <https://github.com/google/fonts/tree/main/ofl/lilitaone> |
| Virgil | v001.001，Copyright (c) 2011 Your Own Font Foundry | SIL Open Font License 1.1（完整 OFL 1.1 文本嵌入 `.woff2`） | <https://github.com/excalidraw/virgil> |
| Comic Shanns | v1.3.0，Copyright (c) 2018 Shannon Miwa、2023 Jesus Gonzalez、2023 Rodrigo Batista de Moraes、2024 Fini Jastrow、2024 Kyle Beechly | MIT License（完整 MIT 文本嵌入 `.woff2`） | <https://github.com/shannpersand/comic-shanns> |
| Assistant（随 `@excalidraw/excalidraw/index.css` 打包） | v3.000，Copyright 2020 The Assistant Project Authors / Copyright 2010 The Source Sans Pro Authors（保留字体名 "Source"） | SIL Open Font License 1.1 | <https://github.com/hafontia/Assistant> |

注：`@excalidraw/excalidraw` 内另含一份 `LiberationSans-Regular.woff2`（实查 SFNT 元数据为 2009 年 v1.05，Copyright 2007 Ascender Corporation，属 GPLv2 + Font Exception，且 Excalidraw 仅将其标为 `serverSide: true` 不供浏览器使用），构建阶段明确排除、不随主仓分发。

## 界面里的材料底图与首页插图

`frontend/src/materials/textures/` 与 `frontend/src/features/home/shots/` 由下列 **CC0 1.0（公有领域，可商用、无需署名）** 素材调色、烘焙或渲染而成，原始文件不随仓库分发：

- [Poly Haven](https://polyhaven.com/license)：`white_maple_veneer`、`natural_walnut_veneer`、`bamboo_veneer`、`cherry_veneer`、`fabric_leather_01`、环境光 `studio_small_09`。
- [ambientCG](https://docs.ambientcg.com/license/)：`Paper005`、`Cork003`、`Metal009`、`Wood089`。
- 雪山照片：Jeff Hollett，[StockSnap GPHSEEFYSJ](https://stocksnap.io/photo/snow-mountain-GPHSEEFYSJ)。
- “小明”字形由 Noto Serif SC（SIL Open Font License 1.1）渲染成图，字体文件不随包。

## 本地模型辅助程序与模型文件（NV6）

- **辅助程序 `moss-voice-local`**（`apps/moss-voice-local/`）以 **GPL-3.0-or-later** 单独发布，全文见 `apps/moss-voice-local/COPYING`。原因：它静态链接的 sherpa-onnx（Apache-2.0）预编译库包含 espeak-ng（GPL-3.0）。MOSS 本体（MIT）不链接它，只经标准输入输出通信；分发安装包时须一并提供该目录源码与 `COPYING`（技术书 §11.2，V5）。
- **模型文件不随 MOSS 分发**：由用户在语音中心按需从官方发布地址（或用户填写的镜像）下载，各自适用其上游许可：Silero VAD（MIT）、TEN-VAD（Apache-2.0 附加条款：不得以与 Agora 竞争的方式部署，详见 TEN-framework/ten-vad 的 LICENSE）、SenseVoice（模型目录内 `LICENSE`）、X-ASR 流式识别（Apache-2.0，Gilgamesh-J/X-ASR）、Qwen3-ASR 0.6B（Apache-2.0，sherpa-onnx `sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25`）、FireRedASR2-CTC（Apache-2.0，sherpa-onnx `sherpa-onnx-fire-red-asr2-ctc-zh_en-int8-2026-02-25`）、Kokoro v1.0 / v1.1（Apache-2.0，模型目录内 `LICENSE`）、Matcha 中英（Apache-2.0，ModelScope dengcunqin/matcha_tts_zh_en_20251010）及其声码器 `vocos-16khz-univ.onnx`（sherpa-onnx `vocoder-models` 发布）、Qwen3-TTS 0.6B / 1.7B CustomVoice GGUF（Apache-2.0，Hugging Face `sakasegawa/Qwen3-TTS-12Hz-0.6B-CustomVoice-GGUF` 与 `sakasegawa/Qwen3-TTS-12Hz-1.7B-CustomVoice-GGUF`）、Qwen3-TTS 1.7B Base 零样本克隆 GGUF（Apache-2.0，Hugging Face `audio-cpp/audio.cpp-gguf` `Qwen3-TTS-12Hz-1.7B-Base-GGUF/qwen3-tts-12hz-1.7b-base-q8_0_v2.gguf`）、ZipVoice Distill（**权重 CC-BY-NC-4.0 仅限非商用** / 推理代码 Apache-2.0，sherpa-onnx `sherpa-onnx-zipvoice-distill-int8-zh-en-emilia` 与声码器 `vocos_24khz.onnx`）、MOSS 原声中文 VITS（**仅限非商用**：Hugging Face `OpenMOSS/moss-vits-onnx-model` 的 `MODEL_LICENSE` 禁止商用、军事与违法用途，声线取自电影《流浪地球》1、2 原声，版权归片方与配音演员；MOSS 只在用户点下载时从原地址拉取、不随安装包分发；所配注音词表 `lexicon.txt`、`tokens.txt` 与数字 / 日期 / 电话读法规则 `number.fst` / `date.fst` / `phone.fst` 取自 sherpa-onnx 官方中文 VITS 包 `csukuangfj/vits-zh-hf-fanchen-C`，不下载该包的模型）、Laya 多语种决策（Apache-2.0，ConvAIInnovations/laya-multilingual）、OneJev 1.6 0.8B / 4B / 9B GGUF（Apache-2.0，OmniJev/OneJev1.6-*-GGUF）、Qwen3-VL / Qwen3.5 2B & 4B GGUF（Apache-2.0，Qwen / Unsloth GGUF）。OneJev 与本地视觉按需下载的推理程序 `llama-server` 来自官方 [ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp) `b12167` 预编译包（MIT License，解压含上游 `LICENSE`），Qwen3-TTS CustomVoice 按需下载的独立推理程序 `speech` 来自官方 [nyosegawa/speech.cpp](https://github.com/nyosegawa/speech.cpp) `v0.10.1` 预编译包（MIT License），Qwen3-TTS 1.7B Base 声音克隆按需下载的独立推理程序 `audiocpp_server` 来自官方 [0xShug0/audio.cpp](https://github.com/0xShug0/audio.cpp) `v0.9.6` 预编译包（Apache-2.0，解压含上游 `LICENSE`），MOSS 只经本机回环 HTTP 或子进程调用、不链接。所有文件下载后均校验 SHA-256。

## 设备唤醒词模型与屏幕中文字库文件（n61 / n81 / n83）

- `crates/moss-xiaozhi-display/assets/esp-sr/` 下的 MultiNet7 中文模型 `mn7_cn`、`fst` 命令词表与 WakeNet9 `wn9_nihaoxiaozhi_tts` 原样取自乐鑫 [ESP-SR](https://github.com/espressif/esp-sr)（经 [78/xiaozhi-assets-generator](https://github.com/78/xiaozhi-assets-generator) 提交 `55517b40d724014faff00f941ca700cbf9d14b51` 转载，MIT，Copyright (c) 2025 Shenzhen Xinzhi Future Technology Co., Ltd.）。ESP-SR 使用 ESPRESSIF MIT License（仅限在乐鑫芯片产品上使用），全文见同目录 `LICENSE`。MOSS 只把它们打进下发给 ESP32 小智设备的资源包，桌面端不运行这些模型。资源包格式参照 xiaozhi-assets-generator 的 `SpiffsGenerator` / `WakenetModelPacker` 用 Rust 重写。
- `crates/moss-xiaozhi-display/assets/xiaozhi-fonts/` 下的 `font_noto_sans_common_{14_1,16_4,20_4,30_4}.bin` 与 `basic.json` 原样取自官方 [78/xiaozhi-fonts](https://github.com/78/xiaozhi-fonts) 提交 `d45dbc64052d57048f20ab1770074172ce9eb53b`（打包构建脚本为 Apache-2.0；字形源为 Google Noto Sans / Noto Sans CJK，SIL Open Font License 1.1，全文见同目录 `OFL.txt`）。服务端第 3 层全量动态补字分片包 `noto-v1-full.tar.gz`（含简/繁/日/韩/泰/阿 7 套分片 × 4 档字号，共 48,662 字，同属 `78/xiaozhi-fonts` 与 SIL Open Font License 1.1）不随安装包分发，由内置语音服务按需从官方 `https://files.xiaozhi.me/assets/fonts/noto-v1-full.tar.gz` 下载并校验 SHA-256 后用于 `glyph_push` v1 缺失字模动态下发。

## 借用或参考的项目

| 项目 | 仓库 | 锁定提交 | 许可证 | 用途 |
| --- | --- | --- | --- | --- |
| haimen | <https://github.com/shenjingnan/haimen> | `513d9e6` | MIT，Copyright (c) 2026 shenjingnan | 小智设备协议（二进制帧 v2/v3、消息类型）、播放节奏与连续性泵、切句与聚合、Claude Code / Codex 调用方式 |
| xiaozhi-esp32-server | <https://github.com/xinnan-tech/xiaozhi-esp32-server> | `7a260ee` | MIT，Copyright (c) 2025 xinnan-tech | 设备鉴权与 OTA 语义、VAD 参数、对话与工具调度、设备 MCP、插件、记忆、视觉、固件下发规则（按行为用 Rust 重写） |
| xiaozhi-client | <https://github.com/shenjingnan/xiaozhi-client> | `fe3c382` | MIT，Copyright (c) 2025 shenjingnan | 多接入点、工具命名与开关、第三方 MCP 聚合、心跳与重连（按思路用 Rust 重写） |
| univoice（Rust 版，`main-rs` 分支） | <https://github.com/shenjingnan/univoice> | `021113f` | MIT，Copyright (c) 2026 shenjingnan | 豆包流式识别与双向流式合成的二进制帧协议，已移植到 `crates/moss-voice-providers/src/doubao/{sauc.rs,bidirection.rs}`（NV7；按 crates.io 0.1.6 源码移植，与该提交对应） |
| msedge-tts | <https://github.com/hs-CN/msedge-tts> | `79d6d83` | MIT，Copyright (c) 2024 shuai.huang | 微软 Edge 在线朗读 WebSocket 握手 `Sec-MS-GEC` v2 校验令牌计算与帧结构，已移植到 `crates/moss-voice-providers/src/edge/drm.rs`（n167；按 crates.io 0.4.1 源码移植，与该提交对应） |
| OneJev | <https://github.com/OmniJev/OneJev> | `main`（1.6） | Apache-2.0，OmniJev | `qev-labels-v2` / `onejev-slot-v2` 结构化提示词格式与单 token 对数概率读出规则，已在 `crates/moss-voice/src/onejev.rs` 按协议用 Rust 重写 |
| models.dev | <https://github.com/anomalyco/models.dev> | `dev`（`api.json`） | MIT，Copyright (c) 2025 models.dev | 公开模型能力、模态、发布日期与上下文窗口数据目录，经 `scripts/sync-model-catalog-snapshot.mjs` 精简生成内置快照 `crates/moss-ai-protocol/data/model_catalog_snapshot.json` 并由 `crates/moss-ai-protocol/src/model_catalog.rs` 解析 |

## 许可文本

以上 MIT 许可项目都使用相同的 MIT 许可正文，只是版权行不同（见上表）：

```text
MIT License

Copyright (c) <年份> <版权人>

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

本文件中的许可正文已与上述 MIT 仓库的 `LICENSE` 文件逐行核对（2026-10-07；`msedge-tts` 于 2026-11-29 核对；`models.dev` 于 2026-12-22 核对）。
