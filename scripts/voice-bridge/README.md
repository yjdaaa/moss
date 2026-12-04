# IndexTTS 流式转接脚本（`scripts/voice-bridge/`）

将用户自备 N 卡机器上的官方 [index-tts/index-tts](https://github.com/index-tts/index-tts)（IndexTTS 2.5 / 2.0 / 1.x）包装为兼容 GPT-SoVITS `api_v2` `POST /tts`（及 `/v1/audio/speech`）的流式 WAV 服务，供 MOSS 语音中心的「GPT-SoVITS / IndexTTS（自建克隆 · N卡流式）」接口直连。

同一台电脑上使用时，可在 MOSS「模型 → 本机声音克隆」准备受管 IndexTTS。MOSS 自动选取满足条件的 GPU、准备私有 Python，在回环动态端口启动并试听，通过后由用户启用。以下步骤用于单独部署和自建服务直连。

## 内置预置参考干声（`scripts/voice-bridge/voices/`）

本目录随附 4 条 24 kHz 单声道干净中文参考干声（时长约 3.8～4.5 秒，符合 GPT-SoVITS 3～10 秒要求与 IndexTTS 零样本参考要求），在 MOSS 语音中心「参考音频路径」下拉框可直接点选并自动带入配对原话：

| 预设路径 | 音色特点 | 配对参考音频原话（GPT-SoVITS 自动填入） |
| --- | --- | --- |
| `voices/xiaoxiao.wav` | 晓晓 · 温暖自然女声 | `你好，我是小智，木板放好之后随时跟我说一声。` |
| `voices/yunxi.wav` | 云希 · 阳光青年男声 | `设备已经准备就绪，告诉我你想刻什么图案吧。` |
| `voices/xiaoyi.wav` | 晓伊 · 活泼清脆女声 | `收到你的指令了，我先帮你生成一份预览看看效果。` |
| `voices/yunjian.wav` | 云健 · 沉稳磁性男声 | `参数已经核对完毕，确认无误后我们就可以开始加工。` |

- **GPT-SoVITS 快速使用**：把 `voices/` 整个文件夹拷到 N 卡机器的 GPT-SoVITS 根目录（`api_v2.py` 同级目录），MOSS 里点下拉选任意一条即同时填好路径和原话。
- **IndexTTS 快速使用**：把 `indextts_server.py` 与 `voices/` 一起放在 N 卡机器上直接运行，未传 `--ref-audio` 时自动挂载同级 `voices/`（默认 `xiaoxiao.wav`），MOSS 里选 `default` 或 `voices/*.wav` 均可直接使用。

## 安全与必填约定

- **默认仅监听本机回环**：`--host` 默认 `127.0.0.1`（端口默认 `9881`）。若跨机器监听 `0.0.0.0` 或局域网地址且未设 `--api-key`，启动时会在标准错误打印醒目中文安全警告，提示局域网内任何设备都可使用这张显卡，建议加 `--api-key <token>`。
- **参考音频目录沙箱**：未传 `--ref-audio` 与 `--voices-dir` 时仅允许挂载脚本同级 `voices/` 目录（若移除了 `voices/` 且未传参数则直接报错退出，绝不默认开放当前工作目录 `cwd`）。

## 启动示例

1. **MOSS 与 IndexTTS 在同一台机器**（默认 `127.0.0.1:9881`，自动挂载同级 `voices/`）：

```bash
python indextts_server.py --port 9881 --model-dir checkpoints --fp16
```

MOSS 语音中心「语音合成」点 `IndexTTS（自建流式）`，直接保存即可（参考音频下拉可随时切换 `default` 或 `voices/yunxi.wav` 等）。

2. **IndexTTS 跑在局域网另一台 N 卡主机**（建议启用 `--api-key`）：

```bash
python indextts_server.py --host 0.0.0.0 --port 9881 --model-dir checkpoints --fp16 --api-key <token>
```

MOSS 语音中心「语音合成」填 `http://<device-ip>:9881`，密钥填 `<token>`，模型选 `indextts`，参考音频路径填 `default`（或 `--voices-dir` 下的相对 WAV 文件名）。

## 运行单测

单测不依赖 GPU 与 `torch`，可直接以隔离模式运行：

```bash
python3 -I scripts/voice-bridge/test_indextts_server.py
```
