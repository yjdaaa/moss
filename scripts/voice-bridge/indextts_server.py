#!/usr/bin/env python3
"""MOSS 配套 IndexTTS / IndexTTS2 流式语音合成服务端（兼容 GPT-SoVITS api_v2 /tts 与 OpenAI /v1/audio/speech）。

特点：
- 零额外 Web 框架依赖：仅用 Python 标准库 http.server + IndexTTS 自带的 torch/numpy 即可运行；
- 自动适配 IndexTTS 2.5 / 2.0 / 1.5：支持 stream_return=True 时按 HTTP chunked 边算边推 16-bit WAV 流，
  客户端打断（断开连接）时立即停止生成器推理以释放 N 卡显存；旧版无流式接口时自动回退整句合成；
- 参考音频目录限制在 --voices-dir 内，拒绝路径穿越；支持可选 --api-key Bearer 鉴权。

在 N 卡机器（已安装官方 index-tts 环境）上的启动示例：
  python indextts_server.py --host 0.0.0.0 --port 9881 --model-dir checkpoints --ref-audio prompt.wav --fp16
"""

from __future__ import annotations

import argparse
import contextlib
import hmac
import inspect
import json
import os
import struct
import sys
import tempfile
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Iterator, Tuple

MAX_BODY_BYTES = 64 * 1024


def build_streaming_wav_header(sample_rate: int, channels: int = 1, bits_per_sample: int = 16) -> bytes:
    """构造无界长度（0xFFFFFFFF）的标准 44 字节 WAV 头，与 GPT-SoVITS api_v2.py 流式头兼容。"""
    byte_rate = sample_rate * channels * (bits_per_sample // 8)
    block_align = channels * (bits_per_sample // 8)
    return struct.pack(
        "<4sI4s4sIHHIIHH4sI",
        b"RIFF",
        0xFFFFFFFF,
        b"WAVE",
        b"fmt ",
        16,
        1,
        channels,
        sample_rate,
        byte_rate,
        block_align,
        bits_per_sample,
        b"data",
        0xFFFFFFFF,
    )


def to_pcm16_mono_bytes(audio: Any) -> bytes:
    """将 torch.Tensor / numpy.ndarray（浮点或整型，单/多声道）统一转为 16-bit 小端单声道 PCM 字节。"""
    import numpy as np

    if hasattr(audio, "detach"):
        arr = audio.detach().cpu().numpy()
    else:
        arr = np.asarray(audio)

    arr = np.squeeze(arr)
    if arr.ndim == 0 or arr.size == 0:
        return b""

    orig_dtype = arr.dtype
    if np.issubdtype(orig_dtype, np.floating):
        scaled = arr.astype(np.float32) * 32767.0
    elif orig_dtype == np.int32:
        scaled = arr.astype(np.float32) / 65536.0
    else:
        scaled = arr.astype(np.float32)

    if scaled.ndim == 2:
        # 兼容 (channels, samples) 与 (samples, channels)
        if scaled.shape[0] <= 8 and scaled.shape[0] < scaled.shape[1]:
            scaled = scaled.mean(axis=0)
        else:
            scaled = scaled.mean(axis=1)

    pcm16 = np.clip(scaled, -32768.0, 32767.0).astype("<i2")
    return pcm16.tobytes()


class IndexTtsEngine:
    """封装 IndexTTS 1.x / 2.x / 2.5 推理差异，线程安全串行占用单张 GPU。"""

    def __init__(self, model_dir: Path, cfg_path: Path, fp16: bool = True) -> None:
        self.lock = threading.Lock()
        self.model, self.variant = self._load_model(model_dir, cfg_path, fp16)
        sig = inspect.signature(self.model.infer)
        self.infer_params = set(sig.parameters.keys())
        self.supports_stream = "stream_return" in self.infer_params
        self.prompt_kw = (
            "spk_audio_prompt"
            if "spk_audio_prompt" in self.infer_params
            else "audio_prompt"
        )
        self.default_sr = int(getattr(self.model, "sample_rate", 24000) or 24000)

    @staticmethod
    def _load_model(model_dir: Path, cfg_path: Path, fp16: bool) -> Tuple[Any, str]:
        loaders = [
            ("indextts.infer_v2_5", "IndexTTS2"),
            ("indextts.infer_v2", "IndexTTS2"),
            ("indextts.infer", "IndexTTS"),
        ]
        last_err: Exception | None = None
        for mod_name, cls_name in loaders:
            try:
                mod = __import__(mod_name, fromlist=[cls_name])
                cls = getattr(mod, cls_name)
                init_params = set(inspect.signature(cls.__init__).parameters.keys())
                kwargs: dict[str, Any] = {
                    "cfg_path": str(cfg_path),
                    "model_dir": str(model_dir),
                }
                if "use_fp16" in init_params:
                    kwargs["use_fp16"] = fp16
                elif "is_fp16" in init_params:
                    kwargs["is_fp16"] = fp16
                instance = cls(**kwargs)
                return instance, f"{mod_name}.{cls_name}"
            except ImportError as exc:
                last_err = exc
                continue
        raise RuntimeError(
            f"未找到 indextts 包，请在已安装官方 index-tts 的 Python 环境中运行（{last_err}）"
        )

    def synthesize_chunks(self, text: str, ref_wav: Path) -> Iterator[Tuple[int, bytes]]:
        """生成器：逐块返回 (sample_rate, pcm16_le_bytes)。外层迭代中止时立即释放 GPU 锁。"""
        with self.lock:
            kwargs: dict[str, Any] = {
                self.prompt_kw: str(ref_wav),
                "text": text,
            }
            if self.supports_stream:
                kwargs["stream_return"] = True
                if "output_path" in self.infer_params:
                    kwargs["output_path"] = None
                gen = self.model.infer(**kwargs)
                close_fn = getattr(gen, "close", None)
                try:
                    for item in gen:
                        sr, audio = self._unpack_chunk(item)
                        pcm = to_pcm16_mono_bytes(audio)
                        if pcm:
                            yield sr, pcm
                finally:
                    if callable(close_fn):
                        close_fn()
                return

            with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
                tmp_path = Path(tmp.name)
            try:
                kwargs["output_path"] = str(tmp_path)
                res = self.model.infer(**kwargs)
                if tmp_path.is_file() and tmp_path.stat().st_size > 44:
                    with wave.open(str(tmp_path), "rb") as wf:
                        sr = wf.getframerate()
                        channels = wf.getnchannels()
                        width = wf.getsampwidth()
                        frames = wf.readframes(wf.getnframes())
                    if channels == 1 and width == 2:
                        yield sr, frames
                    elif width in (2, 4):
                        import numpy as np

                        dtype = "<i2" if width == 2 else "<i4"
                        arr = np.frombuffer(frames, dtype=dtype)
                        if channels > 1:
                            arr = arr.reshape(-1, channels)
                        yield sr, to_pcm16_mono_bytes(arr)
                elif res is not None:
                    sr, audio = self._unpack_chunk(res)
                    pcm = to_pcm16_mono_bytes(audio)
                    if pcm:
                        yield sr, pcm
            finally:
                tmp_path.unlink(missing_ok=True)

    def _unpack_chunk(self, item: Any) -> Tuple[int, Any]:
        if isinstance(item, tuple) and len(item) == 2:
            first, second = item
            if isinstance(first, int):
                return first, second
            if isinstance(second, int):
                return second, first
        return self.default_sr, item


class MockSineEngine:
    """仅用于 --mock-sine 自检联调（免 GPU 验证 MOSS 流式 WAV 协议连通性）。"""

    variant = "mock-sine"
    supports_stream = True

    def synthesize_chunks(self, text: str, _ref_wav: Path) -> Iterator[Tuple[int, bytes]]:
        import math

        sr = 24000
        total = max(1, min(len(text), 20)) * 1200
        step = 2400
        for offset in range(0, total, step):
            count = min(step, total - offset)
            buf = bytearray(count * 2)
            for i in range(count):
                val = int(math.sin((offset + i) * 440.0 * 2.0 * math.pi / sr) * 6000.0)
                struct.pack_into("<h", buf, i * 2, val)
            yield sr, bytes(buf)


def resolve_ref_audio(raw_ref: str, default_ref: Path | None, voices_root: Path) -> Path:
    clean = (raw_ref or "").strip()
    if not clean or clean.lower() == "default":
        if default_ref is None or not default_ref.is_file():
            raise FileNotFoundError("服务端启动时未指定有效的 --ref-audio，请在请求中提供参考音频文件名")
        return default_ref

    candidate = Path(clean)
    if (
        candidate.is_absolute()
        or bool(candidate.drive)
        or bool(candidate.anchor)
        or ".." in candidate.parts
    ):
        raise PermissionError("出于安全限制，仅允许填写 --voices-dir 目录内的相对音频文件名（或填 default）")

    resolved = (voices_root / candidate).resolve()
    root_resolved = voices_root.resolve()
    if resolved != root_resolved and root_resolved not in resolved.parents:
        raise PermissionError("参考音频路径超出允许目录范围")
    if not resolved.is_file():
        raise FileNotFoundError(f"参考音频不存在: {candidate.as_posix()}")
    return resolved


def make_handler(engine: Any, default_ref: Path | None, voices_root: Path, api_key: str):
    class TtsHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt: str, *args: Any) -> None:
            sys.stderr.write(f"[indextts-bridge] {self.address_string()} - {fmt % args}\n")

        def _check_auth(self) -> bool:
            if not api_key:
                return True
            auth = self.headers.get("Authorization", "")
            prefix = "Bearer "
            token = auth[len(prefix) :].strip() if auth.startswith(prefix) else ""
            if hmac.compare_digest(token.encode("utf-8"), api_key.encode("utf-8")):
                return True
            self._send_json(401, {"message": "Unauthorized: invalid Bearer token"})
            return False

        def _send_json(self, status: int, payload: dict[str, Any]) -> None:
            body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def _write_chunk(self, data: bytes) -> None:
            if not data:
                return
            self.wfile.write(f"{len(data):X}\r\n".encode("ascii"))
            self.wfile.write(data)
            self.wfile.write(b"\r\n")
            self.wfile.flush()

        def do_GET(self) -> None:
            path = self.path.split("?", 1)[0]
            if path in ("/health", "/v1/models", "/models"):
                if not self._check_auth():
                    return
                self._send_json(
                    200,
                    {
                        "ok": True,
                        "engine": getattr(engine, "variant", "indextts"),
                        "streaming": bool(getattr(engine, "supports_stream", False)),
                        "default_ref": default_ref.name if default_ref else None,
                        "data": [{"id": "indextts", "object": "model"}],
                    },
                )
                return
            self._send_json(404, {"message": "Not Found: use POST /tts"})

        def do_POST(self) -> None:
            path = self.path.split("?", 1)[0].rstrip("/")
            if path not in ("/tts", "/v1/audio/speech", "/audio/speech"):
                self._send_json(404, {"message": "Not Found: expected POST /tts"})
                return
            if not self._check_auth():
                return

            try:
                length = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                self._send_json(400, {"message": "Invalid Content-Length"})
                return
            if length <= 0 or length > MAX_BODY_BYTES:
                self._send_json(400, {"message": "Request body empty or too large"})
                return

            try:
                payload = json.loads(self.rfile.read(length).decode("utf-8"))
            except Exception:
                self._send_json(400, {"message": "Invalid JSON body"})
                return
            if not isinstance(payload, dict):
                self._send_json(400, {"message": "JSON body must be an object"})
                return

            # 同时兼容 GPT-SoVITS (/tts: text + ref_audio_path) 与 OpenAI (/v1/audio/speech: input + voice)
            text = str(payload.get("text") or payload.get("input") or "").strip()
            raw_ref = str(payload.get("ref_audio_path") or payload.get("voice") or "default").strip()
            if not text:
                self._send_json(400, {"message": "text cannot be empty"})
                return

            try:
                ref_wav = resolve_ref_audio(raw_ref, default_ref, voices_root)
            except FileNotFoundError as exc:
                self._send_json(400, {"message": f"ref_audio not exist: {exc}"})
                return
            except PermissionError as exc:
                self._send_json(400, {"message": f"ref_audio rejected: {exc}"})
                return

            with contextlib.closing(iter(engine.synthesize_chunks(text, ref_wav))) as gen:
                try:
                    first = next(gen, None)
                except Exception as exc:
                    self._send_json(500, {"message": f"synthesis failed: {exc}"})
                    return

                if first is None:
                    self._send_json(500, {"message": "synthesis produced empty audio"})
                    return

                sr, first_pcm = first
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", "audio/wav")
                    self.send_header("Transfer-Encoding", "chunked")
                    self.send_header("Cache-Control", "no-store")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self._write_chunk(build_streaming_wav_header(sr, channels=1, bits_per_sample=16))
                    self._write_chunk(first_pcm)
                    for _chunk_sr, pcm in gen:
                        self._write_chunk(pcm)
                    self.wfile.write(b"0\r\n\r\n")
                    self.wfile.flush()
                except ConnectionError:
                    # 客户端已主动断开（含 Windows ConnectionAbortedError / BrokenPipeError / ConnectionResetError），
                    # 退出 with contextlib.closing 块立即关闭生成器并释放 GPU 锁
                    return

    return TtsHandler


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="MOSS IndexTTS / IndexTTS2 流式语音合成服务")
    parser.add_argument("--host", default="0.0.0.0", help="监听地址（局域网访问填 0.0.0.0，仅本机填 127.0.0.1）")
    parser.add_argument("--port", type=int, default=9881, help="监听端口（默认 9881，避开 GPT-SoVITS 默认 9880）")
    parser.add_argument("--repo-dir", default=".", help="index-tts 仓库根目录（含 indextts 包）")
    parser.add_argument("--model-dir", default="checkpoints", help="模型权重目录（默认 checkpoints）")
    parser.add_argument("--cfg-path", default="", help="配置文件路径（默认 <model-dir>/config.yaml）")
    parser.add_argument("--ref-audio", default="", help="默认参考干声 WAV 路径（MOSS 音色栏填 default 时使用）")
    parser.add_argument("--voices-dir", default="", help="允许按相对文件名切换的参考音目录（默认取 --ref-audio 所在目录）")
    parser.add_argument("--fp16", action="store_true", default=True, help="启用 FP16 半精度加速（默认开启）")
    parser.add_argument("--no-fp16", dest="fp16", action="store_false", help="关闭 FP16，使用 FP32")
    parser.add_argument("--api-key", default=os.environ.get("INDEXTTS_API_KEY", ""), help="可选 Bearer 鉴权密钥")
    parser.add_argument("--mock-sine", action="store_true", help="使用免 GPU 正弦波桩测试 MOSS 协议连通性")
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    repo_dir = Path(args.repo_dir).resolve()
    if str(repo_dir) not in sys.path:
        sys.path.insert(0, str(repo_dir))

    default_ref: Path | None = None
    if args.ref_audio:
        default_ref = Path(args.ref_audio).expanduser().resolve()
        if not default_ref.is_file():
            sys.exit(f"错误：指定的 --ref-audio 文件不存在：{default_ref}")

    if args.voices_dir:
        voices_root = Path(args.voices_dir).expanduser().resolve()
    elif default_ref is not None:
        voices_root = default_ref.parent
    else:
        voices_root = Path.cwd().resolve()

    if args.mock_sine:
        engine: Any = MockSineEngine()
    else:
        model_dir = Path(args.model_dir).expanduser()
        if not model_dir.is_absolute():
            model_dir = (repo_dir / model_dir).resolve()
        cfg_path = (
            Path(args.cfg_path).expanduser().resolve()
            if args.cfg_path
            else (model_dir / "config.yaml")
        )
        if not cfg_path.is_file():
            sys.exit(f"错误：未找到模型配置文件 {cfg_path}（请通过 --model-dir 指定 checkpoints 目录）")
        sys.stderr.write(f"[indextts-bridge] 正在加载模型 {model_dir} (fp16={args.fp16})...\n")
        engine = IndexTtsEngine(model_dir=model_dir, cfg_path=cfg_path, fp16=args.fp16)

    handler = make_handler(engine, default_ref, voices_root, args.api_key.strip())
    server = ThreadingHTTPServer((args.host, args.port), handler)
    sys.stderr.write(
        f"[indextts-bridge] 已就绪 ({engine.variant}, streaming={engine.supports_stream}) "
        f"-> http://{args.host}:{args.port}/tts\n"
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
