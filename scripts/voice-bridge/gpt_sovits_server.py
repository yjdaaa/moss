#!/usr/bin/env python3
"""MOSS 受管 GPT-SoVITS 合成桥接程序（只暴露合成接口）。

由 MOSS 在本机私有 Python 环境里启动，不运行上游 api_v2.py：
- 只提供 `POST /tts`（请求体字段与 GPT-SoVITS api_v2 兼容），没有上游的 /control（退出 / 重启）、
  /set_gpt_weights、/set_sovits_weights、/set_refer_audio，也没有 GET 合成接口；
- 仅监听 127.0.0.1，端口由系统分配（--port 0），实际端口写入 --ready-file；
- 每次请求必须带一次性运行密钥（环境变量 GPT_SOVITS_API_KEY，Bearer），浏览器跨源请求（带 Origin）一律拒绝；
- 请求只能用白名单字段，参考录音只能按文件名取自 --voices-dir（或内置示例），不接受任意路径，不接受 aux 参考、种子、权重路径等；
- 模型权重路径来自启动参数，不由请求指定；启动时先合成一句话预热，成功后才写就绪文件；
- 所有联网下载在 MOSS 准备阶段完成，这里强制离线（HF_HUB_OFFLINE / TRANSFORMERS_OFFLINE）。
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import os
import re
import struct
import sys
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Iterator, Sequence, Tuple

MAX_BODY_BYTES = 64 * 1024
MAX_TEXT_CHARS = 2000
MAX_PROMPT_CHARS = 500


def detect_langs() -> tuple[str, ...]:
    """可用语种。韩语依赖 python_mecab_ko（模块名 mecab），它没有 Windows 预编译轮子，Windows 上不提供韩语。"""
    import importlib.util

    langs = ["zh", "en", "ja"]
    if importlib.util.find_spec("mecab") is not None:
        langs.append("ko")
    return tuple(langs)


LANGS = detect_langs()
SPLIT_METHODS = ("cut0", "cut1", "cut2", "cut3", "cut4", "cut5")
# GPT-SoVITS 要求参考录音 3～10 秒（上游以 16 kHz 采样数 48000～160000 判定）。
MIN_REF_SECS = 3.0
MAX_REF_SECS = 10.0
# v2 系列超长参考录音截取的长度，留出余量避免恰好踩在 10 秒边界上。
TRIM_REF_SECS = 9.0
VOICE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.\-]{0,95}\.wav$")
# 只有 v3 以上（v4 / v5）声学模型必须有参考原话；v2 / v2Pro / v2ProPlus 允许留空。
TEXT_REQUIRED_VERSIONS = ("v3", "v4", "v5dev", "v5turbo")
DEFAULT_PROMPT_LANG = "zh"


class RequestError(Exception):
    """可以直接回给 MOSS 的请求错误（HTTP 400）。"""


def build_streaming_wav_header(sample_rate: int, channels: int = 1, bits_per_sample: int = 16) -> bytes:
    """无界长度（data 长度 0xFFFFFFFF）的 44 字节 WAV 头，MOSS 的流式 WAV 解码器按此解析。"""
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


def parse_request(payload: Any, version: str) -> dict[str, Any]:
    """校验请求体并只保留白名单字段；返回交给合成引擎的参数。"""
    if not isinstance(payload, dict):
        raise RequestError("JSON body must be an object")
    text = str(payload.get("text") or "").strip()
    if not text:
        raise RequestError("text cannot be empty")
    if len(text) > MAX_TEXT_CHARS:
        raise RequestError(f"text too long (max {MAX_TEXT_CHARS} chars)")
    text_lang = str(payload.get("text_lang") or "").strip().lower()
    if text_lang not in LANGS:
        raise RequestError(f"text_lang must be one of {', '.join(LANGS)}")
    prompt_lang = str(payload.get("prompt_lang") or DEFAULT_PROMPT_LANG).strip().lower()
    if prompt_lang not in LANGS:
        raise RequestError(f"prompt_lang must be one of {', '.join(LANGS)}")
    prompt_text = str(payload.get("prompt_text") or "").strip()
    if len(prompt_text) > MAX_PROMPT_CHARS or any(ord(c) < 32 for c in prompt_text):
        raise RequestError("prompt_text is too long or contains control characters")
    if version in TEXT_REQUIRED_VERSIONS and not prompt_text:
        raise RequestError("prompt_text cannot be empty: 此模型需要参考录音原话（请在本机声音克隆里填写参考录音说的那句话）")
    media_type = str(payload.get("media_type") or "wav").strip().lower()
    if media_type != "wav":
        raise RequestError("only media_type=wav is supported")
    split = str(payload.get("text_split_method") or "cut5").strip().lower()
    if split not in SPLIT_METHODS:
        raise RequestError("text_split_method is not supported")
    try:
        speed = float(payload.get("speed_factor", 1.0))
    except (TypeError, ValueError):
        raise RequestError("speed_factor must be a number") from None
    if not (0.5 <= speed <= 2.0):
        raise RequestError("speed_factor must be between 0.5 and 2.0")
    ref = str(payload.get("ref_audio_path") or "").strip()
    return {
        "text": text,
        "text_lang": text_lang,
        "prompt_lang": prompt_lang,
        "prompt_text": prompt_text,
        "text_split_method": split,
        "speed_factor": speed,
        "ref": ref,
    }


class VoiceBook:
    """参考录音只能取自 voices 目录里的 .wav 文件名，或启动时挂载的内置示例。"""

    def __init__(self, voices_dir: Path, sample: Path | None, work_dir: Path) -> None:
        self.voices_dir = voices_dir.resolve()
        self.sample = sample.resolve() if sample else None
        self.work_dir = work_dir
        self._trim_lock = threading.Lock()

    def resolve(self, name: str) -> Path:
        if not VOICE_NAME.match(name):
            raise RequestError("参考音频名称无效：只能是参考音色目录里的 .wav 文件名")
        if self.sample is not None and name == self.sample.name:
            return self.sample
        candidate = (self.voices_dir / name).resolve()
        if candidate.parent != self.voices_dir or not candidate.is_file():
            raise RequestError(f"参考音频不存在：{name}")
        return candidate

    def prepare(self, name: str, version: str, prompt_text: str) -> Tuple[Path, str]:
        """返回可直接交给 GPT-SoVITS 的参考录音路径与参考原话。

        - 时长不足 3 秒：报错；
        - 超过 10 秒：v2 系列截取开头 9 秒、不再带原话（原话对不上被截掉的部分）；v3 以上要求用户重录。
        """
        path = self.resolve(name)
        seconds = wav_seconds(path)
        if seconds < MIN_REF_SECS:
            raise RequestError(f"参考音频太短（{seconds:.1f} 秒）：GPT-SoVITS 需要 3～10 秒的清晰录音")
        if seconds <= MAX_REF_SECS:
            return path, prompt_text
        if version in TEXT_REQUIRED_VERSIONS:
            raise RequestError(
                f"参考音频 {seconds:.1f} 秒超过 10 秒：此模型要求 3～10 秒并带原话，请重新录一段 5～8 秒的清晰录音"
            )
        return self._trim(path, TRIM_REF_SECS), ""

    def _trim(self, path: Path, seconds: float) -> Path:
        stat = path.stat()
        key = hashlib.sha256(f"{path.name}:{stat.st_size}:{stat.st_mtime_ns}".encode()).hexdigest()[:16]
        target = self.work_dir / f"trim_{key}.wav"
        with self._trim_lock:
            if target.is_file():
                return target
            self.work_dir.mkdir(parents=True, exist_ok=True)
            with wave.open(str(path), "rb") as src:
                params = src.getparams()
                keep = int(params.framerate * seconds)
                frames = bytearray(src.readframes(keep))
            width = params.sampwidth
            if width == 2 and params.nchannels >= 1:
                # 末尾 30 毫秒淡出，避免截断处爆音
                fade = min(len(frames) // (2 * params.nchannels), int(params.framerate * 0.03))
                total = len(frames) // (2 * params.nchannels)
                for i in range(fade):
                    gain = 1.0 - (i + 1) / fade
                    for ch in range(params.nchannels):
                        offset = ((total - fade + i) * params.nchannels + ch) * 2
                        sample = struct.unpack_from("<h", frames, offset)[0]
                        struct.pack_into("<h", frames, offset, int(sample * gain))
            tmp = target.with_name(target.name + ".tmp")
            with wave.open(str(tmp), "wb") as out:
                out.setparams(params)
                out.writeframes(bytes(frames))
            os.replace(tmp, target)
        return target


def wav_seconds(path: Path) -> float:
    try:
        with wave.open(str(path), "rb") as src:
            rate = src.getframerate()
            frames = src.getnframes()
    except (wave.Error, EOFError, OSError):
        raise RequestError("参考音频不是有效的 WAV 文件") from None
    if rate <= 0:
        raise RequestError("参考音频不是有效的 WAV 文件")
    return frames / rate


class GptSovitsEngine:
    """封装上游 TTS_infer_pack.TTS；一次只允许一个合成请求占用模型。"""

    def __init__(self, source_dir: Path, version: str, device: str, half: bool) -> None:
        self.lock = threading.Lock()
        self.version = version
        pretrained = source_dir / "GPT_SoVITS" / "pretrained_models"
        t2s = pretrained / "s1v3.ckpt"
        if version == "v2ProPlus":
            vits = pretrained / "v2Pro" / "s2Gv2ProPlus.pth"
        elif version == "v5turbo":
            vits = pretrained / "gsv-v5-pretrained" / "s2Gv5turbo.pth"
        else:
            raise ValueError(f"不支持的模型版本：{version}")
        for needed in (t2s, vits):
            if not needed.is_file():
                raise FileNotFoundError(f"缺少模型文件：{needed}")
        os.environ.setdefault("MPLBACKEND", "Agg")
        mpl_raw = os.environ.get("MPLCONFIGDIR", "").strip()
        mpl_dir = Path(mpl_raw) if mpl_raw else (source_dir.parent / "cache" / "mpl")
        try:
            mpl_dir.mkdir(parents=True, exist_ok=True)
            os.environ["MPLCONFIGDIR"] = str(mpl_dir)
        except OSError:
            pass
        install_jieba_fast_shim(source_dir.parent / "cache" / "jieba")
        from GPT_SoVITS.TTS_infer_pack.TTS import TTS, TTS_Config  # type: ignore[import-not-found]

        configs = {
            "custom": {
                "device": device,
                "is_half": half,
                "version": version,
                "t2s_weights_path": str(t2s),
                "vits_weights_path": str(vits),
                "cnhuhbert_base_path": str(pretrained / "chinese-hubert-base"),
                "bert_base_path": str(pretrained / "chinese-roberta-wwm-ext-large"),
            }
        }
        self.config = TTS_Config(configs)
        self.pipeline = TTS(self.config)

    def synthesize(
        self, req: dict[str, Any], ref_path: Path, prompt_text: str
    ) -> Iterator[Tuple[int, bytes]]:
        """逐段返回 (采样率, 16 位小端单声道 PCM)。调用方负责持有 self.lock。"""
        import numpy as np

        job = {
            "text": req["text"],
            "text_lang": req["text_lang"],
            "ref_audio_path": str(ref_path),
            "prompt_text": prompt_text,
            "prompt_lang": req["prompt_lang"],
            "text_split_method": req["text_split_method"],
            "speed_factor": req["speed_factor"],
            "media_type": "wav",
            # 与 api_v2 的 streaming_mode=1 等价：每个文本片段合成完就返回，不并行、不分桶
            "return_fragment": True,
            "streaming_mode": False,
            "parallel_infer": False,
            "split_bucket": False,
            "batch_size": 1,
            "fixed_length_chunk": False,
        }
        generator = self.pipeline.run(job)
        try:
            for rate, chunk in generator:
                data = np.asarray(chunk)
                if data.size == 0:
                    continue
                if data.dtype != np.int16:
                    data = np.clip(np.rint(data.astype(np.float32) * 32767.0), -32768, 32767)
                yield int(rate), data.astype("<i2").tobytes()
        finally:
            generator.close()


def install_jieba_fast_shim(cache_dir: Path | None = None) -> None:
    """jieba_fast 只有源码包（需要 C 编译器），缺失时用同接口的 jieba 代替；缓存目录仅在走垫片路径时设置。"""
    if "jieba_fast" in sys.modules:
        return
    try:
        import jieba_fast  # noqa: F401
        return
    except ImportError:
        pass
    import jieba
    import jieba.posseg

    raw_cache = os.environ.get("MOSS_JIEBA_CACHE_DIR", "").strip()
    resolved_cache = Path(raw_cache) if raw_cache else cache_dir
    if resolved_cache is not None and not getattr(jieba.dt, "initialized", False):
        try:
            resolved_cache.mkdir(parents=True, exist_ok=True)
            jieba.dt.tmp_dir = str(resolved_cache)
        except OSError:
            pass
    sys.modules["jieba_fast"] = jieba
    sys.modules["jieba_fast.posseg"] = jieba.posseg


def make_handler(engine: Any, book: VoiceBook, api_key: str, version: str):
    class TtsHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        timeout = 30

        def log_message(self, fmt: str, *args: Any) -> None:
            sys.stderr.write(f"[gpt-sovits-bridge] {fmt % args}\n")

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

        def _authorized(self) -> bool:
            if self.headers.get("Origin") is not None:
                self._send_json(403, {"message": "browser cross-origin requests are not allowed"})
                return False
            auth = self.headers.get("Authorization", "")
            token = auth[len("Bearer ") :].strip() if auth.startswith("Bearer ") else ""
            if api_key and hmac.compare_digest(token.encode("utf-8"), api_key.encode("utf-8")):
                return True
            self._send_json(401, {"message": "Unauthorized: invalid Bearer token"})
            return False

        def do_GET(self) -> None:  # noqa: N802
            self._send_json(404, {"message": "Not Found: use POST /tts"})

        def do_POST(self) -> None:  # noqa: N802
            if self.path.split("?", 1)[0].rstrip("/") != "/tts":
                self._send_json(404, {"message": "Not Found: expected POST /tts"})
                return
            if not self._authorized():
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
                req = parse_request(payload, version)
                ref_path, prompt_text = book.prepare(req["ref"], version, req["prompt_text"])
            except RequestError as exc:
                self._send_json(400, {"message": str(exc)})
                return
            except (ValueError, UnicodeDecodeError):
                self._send_json(400, {"message": "Invalid JSON body"})
                return
            with engine.lock:
                generator = engine.synthesize(req, ref_path, prompt_text)
                try:
                    try:
                        first = next(generator, None)
                    except Exception as exc:  # 上游合成错误原样告诉 MOSS，便于诊断
                        self._send_json(400, {"message": "tts failed", "Exception": str(exc)})
                        return
                    if first is None:
                        self._send_json(400, {"message": "tts failed", "Exception": "no audio produced"})
                        return
                    rate, first_pcm = first
                    try:
                        self.send_response(200)
                        self.send_header("Content-Type", "audio/wav")
                        self.send_header("Transfer-Encoding", "chunked")
                        self.send_header("Cache-Control", "no-store")
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self._write_chunk(build_streaming_wav_header(rate))
                        self._write_chunk(first_pcm)
                        for _rate, pcm in generator:
                            self._write_chunk(pcm)
                        self.wfile.write(b"0\r\n\r\n")
                        self.wfile.flush()
                    except ConnectionError:
                        # 客户端打断：退出 with 前关闭生成器，立刻释放模型锁
                        return
                finally:
                    generator.close()

    return TtsHandler


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="MOSS 受管 GPT-SoVITS 合成桥接程序")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--source-dir", required=True, help="固定提交的 GPT-SoVITS 源码目录（也是工作目录）")
    parser.add_argument("--voices-dir", required=True, help="允许按文件名取用的参考录音目录")
    parser.add_argument("--work-dir", required=True, help="截取参考录音等临时文件目录")
    parser.add_argument("--sample-ref", required=True, help="内置示例参考录音")
    parser.add_argument("--sample-text", required=True, help="内置示例参考录音的原话")
    parser.add_argument("--version", choices=("v2ProPlus", "v5turbo"), required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--half", action="store_true", help="CUDA 半精度（仅 Ampere 及以上建议开启）")
    parser.add_argument("--ready-file", required=True, help="预热成功后写入实际监听端口")
    parser.add_argument("--watch-parent", action="store_true", help="宿主关闭标准输入时结束进程")
    args = parser.parse_args(argv)
    if args.host != "127.0.0.1":
        parser.error("受管实例只允许监听 127.0.0.1")
    if args.half and args.device != "cuda":
        parser.error("--half 只用于 CUDA")
    return args


def watch_parent() -> None:
    sys.stdin.buffer.read(1)
    os._exit(0)


def main() -> None:
    args = parse_args()
    api_key = os.environ.get("GPT_SOVITS_API_KEY", "").strip()
    if len(api_key) < 32:
        sys.exit("错误：缺少一次性运行密钥（GPT_SOVITS_API_KEY）")
    if args.watch_parent:
        threading.Thread(target=watch_parent, daemon=True).start()
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
    source_dir = Path(args.source_dir).resolve()
    os.chdir(source_dir)
    for entry in (str(source_dir), str(source_dir / "GPT_SoVITS")):
        if entry not in sys.path:
            sys.path.append(entry)

    sys.stderr.write(f"[gpt-sovits-bridge] 正在加载模型 {args.version} ({args.device}, half={args.half})...\n")
    engine = GptSovitsEngine(source_dir, args.version, args.device, args.half)
    book = VoiceBook(Path(args.voices_dir), Path(args.sample_ref), Path(args.work_dir))

    # 预热：合成一句话，确认模型、文本前端与参考录音链路都能用；失败直接退出，由宿主读日志。
    ref_path, prompt_text = book.prepare(Path(args.sample_ref).name, args.version, args.sample_text)
    warm = {
        "text": "你好，世界。",
        "text_lang": "zh",
        "prompt_lang": "zh",
        "text_split_method": "cut5",
        "speed_factor": 1.0,
    }
    produced = 0
    with engine.lock:
        for _rate, pcm in engine.synthesize(warm, ref_path, prompt_text):
            produced += len(pcm)
    if produced == 0:
        sys.exit("错误：预热合成没有产生音频")

    handler = make_handler(engine, book, api_key, args.version)
    server = ThreadingHTTPServer((args.host, args.port), handler)
    server.daemon_threads = True
    port = server.server_address[1]
    ready = Path(args.ready_file)
    staging = ready.with_name(ready.name + ".tmp")
    staging.write_text(str(port), encoding="ascii")
    os.replace(staging, ready)
    sys.stderr.write(f"[gpt-sovits-bridge] 已就绪 ({args.version}) -> http://{args.host}:{port}/tts\n")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
