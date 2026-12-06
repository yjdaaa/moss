#!/usr/bin/env python3
"""MOSS 配套 IndexTTS / IndexTTS2 流式语音合成服务端（兼容 GPT-SoVITS api_v2 /tts 与 OpenAI /v1/audio/speech）。

特点：
- 零额外 Web 框架依赖：仅用 Python 标准库 http.server + IndexTTS 自带的 torch/numpy 即可运行；
- 自动适配 IndexTTS 2.5 / 2.0 / 1.5：支持 stream_return=True 时按 HTTP chunked 边算边推 16-bit WAV 流，
  客户端打断（断开连接）时立即停止生成器推理以释放 N 卡显存；旧版无流式接口时自动回退整句合成；
- 默认仅监听本机回环 127.0.0.1；必须显式指定 --ref-audio 或 --voices-dir（限制在允许目录内，拒绝路径穿越）；
  跨机器开放监听时建议配置 --api-key Bearer 鉴权。

启动示例（已安装官方 index-tts 环境）：
  # 本机同机运行（默认监听 127.0.0.1:9881）：
  python indextts_server.py --port 9881 --model-dir checkpoints --ref-audio prompt.wav --fp16

  # 局域网另一台 N 卡主机供 MOSS（填 http://<device-ip>:9881）调用，建议加 --api-key：
  python indextts_server.py --host 0.0.0.0 --port 9881 --model-dir checkpoints --ref-audio prompt.wav --fp16 --api-key <token>
"""

from __future__ import annotations

import argparse
import contextlib
import hmac
import importlib
import inspect
import ipaddress
import json
import math
import os
import re
import struct
import sys
import tempfile
import threading
import wave
from array import array
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Iterator, Sequence, Tuple

MAX_BODY_BYTES = 64 * 1024
# 上游 index-tts/indextts/infer_v2.py 流式块在 yield 前已执行 clamp(32767 * wav, -32767, 32767)（仍是 float Tensor）；
# 峰值超过 1.5 说明已处于 int16 幅度域，不得二次乘 32767。
FLOAT_PRESCALED_THRESHOLD = 1.5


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


def _pcm16_bytes_stdlib(audio: Any) -> bytes:
    """无 numpy 环境（如 python3 -I 裸标准库单测）的纯标准库量化回退，保持与 numpy 分支完全一致的量级规则。"""
    is_float = False
    is_int32 = False
    if isinstance(audio, array):
        is_float = audio.typecode in ("f", "d")
        is_int32 = audio.typecode in ("i", "l") and audio.itemsize == 4
        data: Any = audio.tolist()
    elif hasattr(audio, "tolist"):
        data = audio.tolist()
    else:
        data = audio

    # 剥除长度为 1 的外层维度（模拟 np.squeeze）
    while isinstance(data, (list, tuple)) and len(data) == 1 and isinstance(data[0], (list, tuple)):
        data = data[0]

    if not isinstance(data, Sequence) or isinstance(data, (bytes, bytearray, str)) or len(data) == 0:
        return b""

    if isinstance(data[0], (list, tuple)):
        rows = len(data)
        cols = len(data[0]) if rows > 0 else 0
        if rows == 0 or cols == 0:
            return b""
        probe = data[0][0]
        if not is_float and not is_int32:
            is_float = isinstance(probe, float)
        if rows <= 8 and rows < cols:
            mono = [sum(float(data[ch][i]) for ch in range(rows)) / rows for i in range(cols)]
        else:
            mono = [sum(float(v) for v in row) / cols for row in data]
    else:
        if not is_float and not is_int32:
            is_float = any(isinstance(v, float) for v in data)
        mono = [float(v) for v in data]

    cleaned: list[float] = []
    for val in mono:
        if math.isnan(val):
            cleaned.append(0.0)
        elif math.isinf(val):
            cleaned.append(32767.0 if val > 0 else -32768.0)
        else:
            cleaned.append(val)

    if is_float:
        peak = max((abs(v) for v in cleaned), default=0.0)
        factor = 1.0 if peak > FLOAT_PRESCALED_THRESHOLD else 32767.0
        scaled = [v * factor for v in cleaned]
    elif is_int32:
        scaled = [v / 65536.0 for v in cleaned]
    else:
        scaled = cleaned

    out = bytearray(len(scaled) * 2)
    for idx, val in enumerate(scaled):
        clamped = max(-32768, min(32767, int(round(val))))
        struct.pack_into("<h", out, idx * 2, clamped)
    return bytes(out)


def to_pcm16_mono_bytes(audio: Any) -> bytes:
    """将 torch.Tensor / numpy.ndarray（浮点或整型，单/多声道）统一转为 16-bit 小端单声道 PCM 字节。

    浮点输入先按峰值判断幅度域：
    - `max(abs(x)) > 1.5`：已是 int16 量级（如上游 `indextts/infer_v2.py` 流式 `yield wav.cpu()` 前已乘 32767），
      不再重复放大，仅做四舍五入与 `[-32768, 32767]` 限幅；
    - `max(abs(x)) <= 1.5`：归一化 `[-1, 1]` 浮点波形（含全 0 静音段），乘 `32767.0` 后限幅转 int16。
    """
    if hasattr(audio, "detach"):
        audio = audio.detach().cpu().numpy()

    try:
        import numpy as np
    except ModuleNotFoundError:
        return _pcm16_bytes_stdlib(audio)

    arr = np.squeeze(np.asarray(audio))
    if arr.ndim == 0 or arr.size == 0:
        return b""

    orig_dtype = arr.dtype
    if np.issubdtype(orig_dtype, np.floating):
        arr_f32 = np.nan_to_num(arr.astype(np.float32), nan=0.0, posinf=32767.0, neginf=-32768.0)
        peak = float(np.max(np.abs(arr_f32)))
        scaled = arr_f32 if peak > FLOAT_PRESCALED_THRESHOLD else arr_f32 * 32767.0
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

    pcm16 = np.clip(np.rint(scaled), -32768.0, 32767.0).astype("<i2")
    return pcm16.tobytes()


def default_sample_rate_for_variant(variant: str) -> int:
    """按已识别的模型版本返回默认采样率（2026-12-01 核实上游 github.com/index-tts/index-tts `main` 分支源码）：
    - IndexTTS 2.0 / 2.5（`indextts/infer_v2.py` 第 546 行固定 `sampling_rate = 22050`，`infer_v2_5` 同构，
      且模型实例不设 `sample_rate` 属性、流式 `yield wav.cpu()` 不带采样率）：22050 Hz；
    - IndexTTS 1.x / 1.5（`indextts/infer.py` 第 308、352、537、568 行固定重采样与输出 `sampling_rate = 24000`）：24000 Hz。
    """
    norm = (variant or "").strip().lower()
    if "infer_v2" in norm or norm == "indextts2" or norm.endswith(".indextts2"):
        return 22050
    return 24000


def resolve_default_sample_rate(model: Any, variant: str) -> int:
    """模型实例若显式带正数 `sample_rate` 属性仍优先使用，否则按模型版本映射采样率。"""
    explicit = getattr(model, "sample_rate", None)
    if not isinstance(explicit, bool) and isinstance(explicit, (int, float)) and int(explicit) > 0:
        return int(explicit)
    return default_sample_rate_for_variant(variant)


def resolve_v25_language(text: str, requested: str) -> str:
    requested = requested.strip().lower()
    if requested in ("zh", "zhen", "en", "ja", "es"):
        return requested
    if re.search(r"[\u3040-\u30ff]", text):
        return "ja"
    if re.search(r"[\u3400-\u9fff]", text):
        return "zhen" if re.search(r"[A-Za-z]", text) else "zh"
    return "en"


def configure_runtime_caches(cache_root: Path | None = None) -> None:
    """在导入上游模型前固定无头绘图后端与持久化缓存目录，避免每次新建临时 worker-* 重扫系统字体库与重建分词词典。"""
    os.environ.setdefault("MPLBACKEND", "Agg")
    mpl_raw = os.environ.get("MPLCONFIGDIR", "").strip()
    mpl_dir = Path(mpl_raw) if mpl_raw else (cache_root / "mpl" if cache_root is not None else None)
    if mpl_dir is not None:
        try:
            mpl_dir.mkdir(parents=True, exist_ok=True)
            os.environ["MPLCONFIGDIR"] = str(mpl_dir)
        except OSError:
            pass

    jieba_raw = os.environ.get("MOSS_JIEBA_CACHE_DIR", "").strip()
    jieba_dir = Path(jieba_raw) if jieba_raw else (cache_root / "jieba" if cache_root is not None else None)
    if jieba_dir is not None:
        try:
            jieba_dir.mkdir(parents=True, exist_ok=True)
            import jieba  # type: ignore[import-not-found]

            if not getattr(jieba.dt, "initialized", False):
                jieba.dt.tmp_dir = str(jieba_dir)
        except (ImportError, OSError):
            pass


class IndexTtsEngine:
    """封装 IndexTTS 1.x / 2.x / 2.5 推理差异，线程安全串行占用单张 GPU。"""

    def __init__(self, model_dir: Path, cfg_path: Path, fp16: bool = True, require_cuda: bool = False) -> None:
        self.lock = threading.Lock()
        self.model, self.variant = self._load_model(model_dir, cfg_path, fp16, require_cuda)
        sig = inspect.signature(self.model.infer)
        self.infer_params = set(sig.parameters.keys())
        self.supports_stream = "stream_return" in self.infer_params
        self.prompt_kw = (
            "spk_audio_prompt"
            if "spk_audio_prompt" in self.infer_params
            else "audio_prompt"
        )
        self.default_sr = resolve_default_sample_rate(self.model, self.variant)

    @staticmethod
    def _load_model(model_dir: Path, cfg_path: Path, fp16: bool, require_cuda: bool = False) -> Tuple[Any, str]:
        configure_runtime_caches()
        loaders = [
            ("indextts.infer_v2_5", "IndexTTS2"),
            ("indextts.infer_v2", "IndexTTS2"),
            ("indextts.infer", "IndexTTS"),
        ]
        last_err: Exception | None = None
        for mod_name, cls_name in loaders:
            try:
                mod = importlib.import_module(mod_name)
            except ModuleNotFoundError as exc:
                # 仅当 indextts 顶层包或当前候选入口模块本身不存在时，才继续尝试旧版入口；
                # 模块内部或模型构建期间缺少第三方依赖（如 librosa / torchaudio / munch）一律原样抛出。
                if exc.name in ("indextts", mod_name):
                    last_err = exc
                    continue
                raise

            cls = getattr(mod, cls_name)
            init_params = set(inspect.signature(cls.__init__).parameters.keys())
            kwargs: dict[str, Any] = {
                "cfg_path": str(cfg_path),
                "model_dir": str(model_dir),
            }
            if require_cuda:
                import torch
                if not torch.cuda.is_available() or not torch.cuda.is_bf16_supported(including_emulation=False):
                    raise RuntimeError("所选显卡无法使用 PyTorch CUDA BF16")
                kwargs["device"] = "cuda:0"
            if "use_bf16" in init_params:
                import torch
                kwargs["use_bf16"] = fp16 and torch.cuda.is_available() and torch.cuda.is_bf16_supported(including_emulation=False)
            elif "use_fp16" in init_params:
                kwargs["use_fp16"] = fp16
            elif "is_fp16" in init_params:
                kwargs["is_fp16"] = fp16
            instance = cls(**kwargs)
            return instance, f"{mod_name}.{cls_name}"

        raise RuntimeError(
            f"未找到 indextts 包，请在已安装官方 index-tts 的 Python 环境中运行（{last_err}）"
        )

    def synthesize_chunks(self, text: str, ref_wav: Path, language: str = "") -> Iterator[Tuple[int, bytes]]:
        """生成器：逐块返回 (sample_rate, pcm16_le_bytes)。外层迭代中止时立即释放 GPU 锁。"""
        with self.lock:
            kwargs: dict[str, Any] = {
                self.prompt_kw: str(ref_wav),
                "text": text,
            }
            if "lang" in self.infer_params:
                kwargs["lang"] = resolve_v25_language(text, language)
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
                        typecode = "h" if width == 2 else "i"
                        raw_arr = array(typecode)
                        raw_arr.frombytes(frames)
                        if sys.byteorder != "little":
                            raw_arr.byteswap()
                        if channels > 1:
                            total = len(raw_arr) - (len(raw_arr) % channels)
                            shaped: Any = [
                                raw_arr[offset : offset + channels].tolist()
                                for offset in range(0, total, channels)
                            ]
                            yield sr, to_pcm16_mono_bytes(shaped)
                        else:
                            yield sr, to_pcm16_mono_bytes(raw_arr)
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

    def synthesize_chunks(self, text: str, _ref_wav: Path, _language: str = "") -> Iterator[Tuple[int, bytes]]:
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


def is_loopback_bind_host(host: str) -> bool:
    """判断监听地址是否仅为本机回环（localhost / 127.0.0.0/8 / ::1）。"""
    cleaned = (host or "").strip().strip("[]")
    if not cleaned:
        return False
    if cleaned.lower() == "localhost":
        return True
    try:
        return ipaddress.ip_address(cleaned).is_loopback
    except ValueError:
        return False


def check_lan_exposure_warning(host: str, api_key: str) -> str | None:
    """绑定非回环地址且未设置 --api-key 时返回醒目中文安全警告；安全配置返回 None。"""
    if is_loopback_bind_host(host) or bool((api_key or "").strip()):
        return None
    display_host = (host or "").strip() or "0.0.0.0"
    return (
        f"[indextts-bridge] 【安全警告】当前监听在非回环地址 {display_host} 且未设置 --api-key！\n"
        "[indextts-bridge] 【安全警告】局域网内任何人都可直接调用这张显卡合成语音，建议加 --api-key <token> 并在 MOSS 填入相同密钥。\n"
    )


def resolve_startup_audio_paths(
    ref_audio: str,
    voices_dir: str,
    bundled_voices_dir: Path | None = None,
) -> Tuple[Path | None, Path]:
    """解析启动时的默认参考音频与允许目录：
    - 显式指定 `--ref-audio` / `--voices-dir` 时严格按参数解析；
    - 两者均未指定时，若脚本同目录自带 `voices/` 干声包且含 `.wav` 文件则自动挂载（优先 `xiaoxiao.wav` 作 `default`），
      否则直接报错退出，绝不默认开放任意当前工作目录（`cwd`）。
    """
    ref_clean = (ref_audio or "").strip()
    voices_clean = (voices_dir or "").strip()
    if not ref_clean and not voices_clean:
        if bundled_voices_dir is not None and bundled_voices_dir.is_dir():
            wavs = sorted(p.resolve() for p in bundled_voices_dir.glob("*.wav") if p.is_file())
            if wavs:
                preferred = next((p for p in wavs if p.name == "xiaoxiao.wav"), wavs[0])
                return preferred, bundled_voices_dir.resolve()
        raise ValueError(
            "未指定参考音频：请通过 --ref-audio 指定默认参考干声 WAV，或通过 --voices-dir 指定允许的参考音频目录（不再默认开放当前工作目录）"
        )

    default_ref: Path | None = None
    if ref_clean:
        default_ref = Path(ref_clean).expanduser().resolve()
        if not default_ref.is_file():
            raise ValueError(f"指定的 --ref-audio 文件不存在：{default_ref}")

    if voices_clean:
        voices_root = Path(voices_clean).expanduser().resolve()
        if not voices_root.is_dir():
            raise ValueError(f"指定的 --voices-dir 目录不存在：{voices_root}")
    else:
        assert default_ref is not None
        voices_root = default_ref.parent

    return default_ref, voices_root


def resolve_ref_audio(raw_ref: str, default_ref: Path | None, voices_root: Path) -> Path:
    clean = (raw_ref or "").strip()
    if not clean or clean.lower() == "default":
        if default_ref is None or not default_ref.is_file():
            raise FileNotFoundError("服务端启动时未指定有效的 --ref-audio，请在请求中提供参考音频文件名")
        return default_ref

    candidate = Path(clean.replace("\\", "/"))
    if (
        candidate.is_absolute()
        or bool(candidate.drive)
        or bool(candidate.anchor)
        or ".." in candidate.parts
    ):
        raise PermissionError("出于安全限制，仅允许填写 --voices-dir 目录内的相对音频文件名（或填 default）")

    root_resolved = voices_root.resolve()
    # 兼容 MOSS 预置下拉传 `voices/xiaoxiao.wav`（当 voices_root 本身即为 `voices/` 目录时自动映射到其下同名文件）
    if (
        len(candidate.parts) == 2
        and candidate.parts[0] == "voices"
        and root_resolved.name == "voices"
        and not (root_resolved / candidate).is_file()
    ):
        candidate = Path(candidate.parts[1])

    resolved = (root_resolved / candidate).resolve()
    if resolved != root_resolved and root_resolved not in resolved.parents:
        raise PermissionError("参考音频路径超出允许目录范围")
    if not resolved.is_file():
        raise FileNotFoundError(f"参考音频不存在: {candidate.as_posix()}")
    return resolved


def make_handler(engine: Any, default_ref: Path | None, voices_root: Path, api_key: str):
    class TtsHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        timeout = 30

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
                available_voices = sorted(
                    p.name for p in voices_root.glob("*.wav") if p.is_file()
                )
                self._send_json(
                    200,
                    {
                        "ok": True,
                        "engine": getattr(engine, "variant", "indextts"),
                        "streaming": bool(getattr(engine, "supports_stream", False)),
                        "default_ref": default_ref.name if default_ref else None,
                        "voices": available_voices,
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

            with contextlib.closing(iter(engine.synthesize_chunks(text, ref_wav, str(payload.get("text_lang") or "")))) as gen:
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


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="MOSS IndexTTS / IndexTTS2 流式语音合成服务")
    parser.add_argument(
        "--host",
        default="127.0.0.1",
        help="监听地址（默认 127.0.0.1 仅本机访问；局域网跨机访问填 0.0.0.0 并建议配合 --api-key）",
    )
    parser.add_argument("--port", type=int, default=9881, help="监听端口（默认 9881，避开 GPT-SoVITS 默认 9880）")
    parser.add_argument("--repo-dir", default=".", help="index-tts 仓库根目录（含 indextts 包）")
    parser.add_argument("--model-dir", default="checkpoints", help="模型权重目录（默认 checkpoints）")
    parser.add_argument("--cfg-path", default="", help="配置文件路径（默认 <model-dir>/config.yaml）")
    parser.add_argument("--ref-audio", default="", help="默认参考干声 WAV 路径（与 --voices-dir 至少填一项；MOSS 填 default 时使用）")
    parser.add_argument("--voices-dir", default="", help="允许按相对文件名切换的参考音目录（未填时取 --ref-audio 所在目录，不再回落当前目录）")
    parser.add_argument("--fp16", action="store_true", default=True, help="启用 FP16 半精度加速（默认开启）")
    parser.add_argument("--no-fp16", dest="fp16", action="store_false", help="关闭 FP16，使用 FP32")
    parser.add_argument("--api-key", default=os.environ.get("INDEXTTS_API_KEY", ""), help="可选 Bearer 鉴权密钥（非回环监听强烈建议设置）")
    parser.add_argument("--ready-file", default="", help="模型加载完成后写入实际监听端口")
    parser.add_argument("--require-cuda", action="store_true", help="要求 CUDA BF16，禁止回退 CPU")
    parser.add_argument("--watch-parent", action="store_true", help="宿主关闭标准输入时结束受管进程")
    parser.add_argument("--mock-sine", action="store_true", help="使用免 GPU 正弦波桩测试 MOSS 协议连通性")
    args = parser.parse_args(argv)
    if args.ready_file and (args.host != "127.0.0.1" or not args.api_key.strip()):
        parser.error("--ready-file 需要回环监听和鉴权")
    if args.watch_parent and not args.ready_file:
        parser.error("--watch-parent 仅用于受管回环实例")
    if args.require_cuda and args.mock_sine:
        parser.error("--require-cuda 需要实际模型")
    return args


def watch_parent() -> None:
    sys.stdin.buffer.read(1)
    os._exit(0)


def main() -> None:
    args = parse_args()
    if args.watch_parent:
        threading.Thread(target=watch_parent, daemon=True).start()
    repo_dir = Path(args.repo_dir).resolve()
    if str(repo_dir) not in sys.path:
        sys.path.insert(0, str(repo_dir))

    bundled_voices = Path(__file__).resolve().parent / "voices"
    try:
        default_ref, voices_root = resolve_startup_audio_paths(
            args.ref_audio,
            args.voices_dir,
            bundled_voices_dir=bundled_voices,
        )
    except ValueError as exc:
        sys.exit(f"错误：{exc}")

    lan_warn = check_lan_exposure_warning(args.host, args.api_key)
    if lan_warn:
        sys.stderr.write(lan_warn)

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
        configure_runtime_caches(model_dir.parent / ".moss-cache")
        sys.stderr.write(f"[indextts-bridge] 正在加载模型 {model_dir} (fp16={args.fp16})...\n")
        engine = IndexTtsEngine(model_dir=model_dir, cfg_path=cfg_path, fp16=args.fp16, require_cuda=args.require_cuda)

    handler = make_handler(engine, default_ref, voices_root, args.api_key.strip())
    server = ThreadingHTTPServer((args.host, args.port), handler)
    port = server.server_address[1]
    if args.ready_file:
        # 先写临时文件再改名，宿主轮询时不会读到写了一半的端口。
        ready = Path(args.ready_file)
        staging = ready.with_name(ready.name + ".tmp")
        staging.write_text(str(port), encoding="ascii")
        os.replace(staging, ready)
    sys.stderr.write(
        f"[indextts-bridge] 已就绪 ({engine.variant}, streaming={engine.supports_stream}) "
        f"-> http://{args.host}:{port}/tts\n"
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
