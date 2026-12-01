# IndexTTS 流式转接脚本（`scripts/voice-bridge/`）

将用户自备 N 卡机器上的官方 [index-tts/index-tts](https://github.com/index-tts/index-tts)（IndexTTS 2.5 / 2.0 / 1.x）包装为兼容 GPT-SoVITS `api_v2` `POST /tts`（及 `/v1/audio/speech`）的流式 WAV 服务，供 MOSS 语音中心的「GPT-SoVITS / IndexTTS（自建克隆 · N卡流式）」接口直连。

## 安全与必填约定

- **默认仅监听本机回环**：`--host` 默认 `127.0.0.1`（端口默认 `9881`）。若跨机器监听 `0.0.0.0` 或局域网地址且未设 `--api-key`，启动时会在标准错误打印醒目中文安全警告，提示局域网内任何设备都可使用这张显卡，建议加 `--api-key <token>`。
- **必须显式指定参考音频范围**：启动时至少指定 `--ref-audio <path>`（默认参考干声 WAV）或 `--voices-dir <path>`（允许按相对文件名切换的参考音目录）之一；两者都未提供时直接报错退出，绝不默认回落到当前工作目录。

## 启动示例

1. **MOSS 与 IndexTTS 在同一台机器**（默认 `127.0.0.1:9881`）：

```bash
python indextts_server.py --port 9881 --model-dir checkpoints --ref-audio prompt.wav --fp16
```

MOSS 语音中心「语音合成」填 `http://127.0.0.1:9881`，模型选 `indextts`，参考音频路径填 `default`。

2. **IndexTTS 跑在局域网另一台 N 卡主机**（建议启用 `--api-key`）：

```bash
python indextts_server.py --host 0.0.0.0 --port 9881 --model-dir checkpoints --ref-audio prompt.wav --fp16 --api-key <token>
```

MOSS 语音中心「语音合成」填 `http://<device-ip>:9881`，密钥填 `<token>`，模型选 `indextts`，参考音频路径填 `default`（或 `--voices-dir` 下的相对 WAV 文件名）。

## 运行单测

单测不依赖 GPU 与 `torch`，可直接以隔离模式运行：

```bash
python3 -I scripts/voice-bridge/test_indextts_server.py
```
