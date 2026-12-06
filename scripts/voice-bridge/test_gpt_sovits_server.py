#!/usr/bin/env python3
"""gpt_sovits_server.py 纯 Python 单元测试（无需 torch / 模型，支持 `python3 -I` 直接运行）。

覆盖：
1. 请求白名单：只认固定字段，语种、切分方法、语速越界和超长文本一律拒绝；
2. 参考录音只能按文件名取自 voices 目录或内置示例，路径穿越、绝对路径、不存在的文件被拒绝；
3. 参考录音时长规则：不足 3 秒报错；v2ProPlus 超过 10 秒截取并清空原话；v5 超过 10 秒或缺原话要求重录；
4. HTTP 面：只有 `POST /tts`，没有上游的 /control、/set_* 与 GET 合成；缺密钥 401、带 Origin 403、正确密钥才合成，
   合成结果以流式 WAV（无界长度头）分块返回；
5. 启动参数：只允许监听 127.0.0.1。
"""

from __future__ import annotations

import http.client
import json
import struct
import sys
import tempfile
import threading
import unittest
import wave
from http.server import ThreadingHTTPServer
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import gpt_sovits_server as bridge  # noqa: E402

TOKEN = "t" * 40


def write_wav(path: Path, seconds: float, rate: int = 16000) -> None:
    frames = int(seconds * rate)
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(struct.pack("<h", 1000) * frames)


class FakeEngine:
    """记录收到的参数，按预设的片段返回 PCM，不加载任何模型。"""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.calls: list[tuple[dict, Path, str]] = []

    def synthesize(self, req, ref_path, prompt_text):
        self.calls.append((req, ref_path, prompt_text))
        yield 32000, b"\x01\x00" * 100
        yield 32000, b"\x02\x00" * 50


class RequestTests(unittest.TestCase):
    def test_whitelist_and_ranges(self) -> None:
        req = bridge.parse_request(
            {"text": " 你好 ", "text_lang": "ZH", "ref_audio_path": "ref_1.wav", "prompt_text": "原话", "aux_ref_audio_paths": ["/etc/passwd"], "t2s_weights_path": "/x"},
            "v2ProPlus",
        )
        self.assertEqual(req["text"], "你好")
        self.assertEqual(req["text_lang"], "zh")
        self.assertEqual(req["ref"], "ref_1.wav")
        self.assertEqual(set(req), {"text", "text_lang", "prompt_lang", "prompt_text", "text_split_method", "speed_factor", "ref"})
        for bad in (
            {"text": "", "text_lang": "zh"},
            {"text": "a" * (bridge.MAX_TEXT_CHARS + 1), "text_lang": "zh"},
            {"text": "你好", "text_lang": "fr"},
            {"text": "你好", "text_lang": "zh", "prompt_lang": "xx"},
            {"text": "你好", "text_lang": "zh", "media_type": "ogg"},
            {"text": "你好", "text_lang": "zh", "text_split_method": "rm -rf"},
            {"text": "你好", "text_lang": "zh", "speed_factor": 9},
            {"text": "你好", "text_lang": "zh", "speed_factor": "fast"},
            {"text": "你好", "text_lang": "zh", "prompt_text": "x\u0000y"},
        ):
            with self.assertRaises(bridge.RequestError, msg=str(bad)):
                bridge.parse_request(bad, "v2ProPlus")
        with self.assertRaises(bridge.RequestError):
            bridge.parse_request([], "v2ProPlus")

    def test_v5_requires_prompt_text_but_v2_does_not(self) -> None:
        payload = {"text": "你好", "text_lang": "zh", "prompt_text": ""}
        bridge.parse_request(payload, "v2ProPlus")
        with self.assertRaises(bridge.RequestError) as ctx:
            bridge.parse_request(payload, "v5turbo")
        self.assertIn("原话", str(ctx.exception))

    def test_korean_needs_the_optional_mecab_module(self) -> None:
        langs = bridge.detect_langs()
        self.assertEqual(langs[:3], ("zh", "en", "ja"))
        self.assertIn(len(langs), (3, 4))


class VoiceBookTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.voices = root / "voices"
        self.voices.mkdir()
        self.sample = root / "moss_sample.wav"
        write_wav(self.sample, 4.0)
        self.book = bridge.VoiceBook(self.voices, self.sample, root / "work")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_only_plain_file_names_inside_the_voices_dir(self) -> None:
        write_wav(self.voices / "ref_1.wav", 5.0)
        self.assertEqual(self.book.resolve("ref_1.wav"), (self.voices / "ref_1.wav").resolve())
        self.assertEqual(self.book.resolve("moss_sample.wav"), self.sample.resolve())
        for bad in ("../ref_1.wav", "/etc/passwd", "sub/ref_1.wav", "ref_1.mp3", "", "..\\x.wav", "ref 1.wav", "missing.wav"):
            with self.assertRaises(bridge.RequestError, msg=bad):
                self.book.resolve(bad)

    def test_symlink_out_of_the_voices_dir_is_rejected(self) -> None:
        outside = Path(self.tmp.name) / "outside.wav"
        write_wav(outside, 5.0)
        link = self.voices / "link.wav"
        try:
            link.symlink_to(outside)
        except OSError:
            self.skipTest("当前系统不允许创建符号链接")
        with self.assertRaises(bridge.RequestError):
            self.book.resolve("link.wav")

    def test_reference_length_rules_per_version(self) -> None:
        write_wav(self.voices / "short.wav", 2.0)
        write_wav(self.voices / "ok.wav", 8.0)
        write_wav(self.voices / "long.wav", 14.0)
        with self.assertRaises(bridge.RequestError) as ctx:
            self.book.prepare("short.wav", "v2ProPlus", "")
        self.assertIn("3～10 秒", str(ctx.exception))
        path, text = self.book.prepare("ok.wav", "v5turbo", "原话")
        self.assertEqual((path.name, text), ("ok.wav", "原话"))
        # v2ProPlus：超长录音截取开头 9 秒并清空原话（原话对不上被截掉的部分）
        path, text = self.book.prepare("long.wav", "v2ProPlus", "原话")
        self.assertEqual(text, "")
        self.assertNotEqual(path.name, "long.wav")
        seconds = bridge.wav_seconds(path)
        self.assertAlmostEqual(seconds, bridge.TRIM_REF_SECS, places=1)
        self.assertLess(seconds, bridge.MAX_REF_SECS)
        # 同一个录音再取时直接复用截取结果
        again, _ = self.book.prepare("long.wav", "v2ProPlus", "原话")
        self.assertEqual(again, path)
        # v5：必须重新录
        with self.assertRaises(bridge.RequestError) as ctx:
            self.book.prepare("long.wav", "v5turbo", "原话")
        self.assertIn("重新录", str(ctx.exception))

    def test_not_a_wav_is_reported_instead_of_crashing(self) -> None:
        (self.voices / "bad.wav").write_bytes(b"not a wav")
        with self.assertRaises(bridge.RequestError):
            self.book.prepare("bad.wav", "v2ProPlus", "")


class HttpSurfaceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        voices = root / "voices"
        voices.mkdir()
        sample = root / "moss_sample.wav"
        write_wav(sample, 4.0)
        write_wav(voices / "ref_1.wav", 6.0)
        self.engine = FakeEngine()
        book = bridge.VoiceBook(voices, sample, root / "work")
        handler = bridge.make_handler(self.engine, book, TOKEN, "v2ProPlus")
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.tmp.cleanup()

    def request(self, method: str, path: str, body: dict | None = None, headers: dict | None = None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        merged = {"Content-Type": "application/json"}
        merged.update(headers or {})
        conn.request(method, path, body=json.dumps(body) if body is not None else None, headers=merged)
        response = conn.getresponse()
        data = response.read()
        conn.close()
        return response.status, data

    def auth(self) -> dict:
        return {"Authorization": f"Bearer {TOKEN}"}

    def payload(self, **extra) -> dict:
        return {"text": "你好，世界。", "text_lang": "zh", "ref_audio_path": "ref_1.wav", "prompt_text": "", **extra}

    def test_only_post_tts_exists(self) -> None:
        for method, path in (
            ("GET", "/tts?text=hi"),
            ("GET", "/control?command=exit"),
            ("GET", "/set_gpt_weights?weights_path=/x"),
            ("GET", "/set_sovits_weights?weights_path=/x"),
            ("GET", "/set_refer_audio?refer_audio_path=/x"),
            ("POST", "/control"),
            ("POST", "/set_gpt_weights"),
            ("POST", "/set_sovits_weights"),
            ("POST", "/tts/../control"),
            ("PUT", "/tts"),
        ):
            status, _ = self.request(method, path, {} if method != "GET" else None, self.auth())
            self.assertIn(status, (404, 501), f"{method} {path} -> {status}")
        self.assertEqual(self.engine.calls, [])

    def test_token_and_origin_checks_come_before_any_synthesis(self) -> None:
        status, _ = self.request("POST", "/tts", self.payload())
        self.assertEqual(status, 401)
        status, _ = self.request("POST", "/tts", self.payload(), {"Authorization": "Bearer wrong"})
        self.assertEqual(status, 401)
        status, _ = self.request("POST", "/tts", self.payload(), {**self.auth(), "Origin": "http://evil.example"})
        self.assertEqual(status, 403)
        self.assertEqual(self.engine.calls, [])

    def test_valid_request_streams_wav_with_an_unbounded_header(self) -> None:
        status, data = self.request("POST", "/tts", self.payload(), self.auth())
        self.assertEqual(status, 200)
        self.assertEqual(data[:4], b"RIFF")
        self.assertEqual(data[8:12], b"WAVE")
        self.assertEqual(struct.unpack("<I", data[24:28])[0], 32000)
        self.assertEqual(struct.unpack("<I", data[40:44])[0], 0xFFFFFFFF)
        self.assertEqual(len(data) - 44, 200 + 100)
        req, ref_path, prompt_text = self.engine.calls[0]
        self.assertEqual(ref_path.name, "ref_1.wav")
        self.assertEqual(prompt_text, "")
        self.assertEqual(req["text"], "你好，世界。")

    def test_bad_requests_are_400_and_never_reach_the_engine(self) -> None:
        for body in (
            self.payload(ref_audio_path="../../etc/passwd"),
            self.payload(ref_audio_path="C:\\Windows\\win.wav"),
            self.payload(ref_audio_path="nope.wav"),
            self.payload(text_lang="fr"),
            self.payload(text=""),
        ):
            status, data = self.request("POST", "/tts", body, self.auth())
            self.assertEqual(status, 400, data)
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        conn.request("POST", "/tts", body=b"{not json", headers={**self.auth(), "Content-Type": "application/json"})
        self.assertEqual(conn.getresponse().status, 400)
        conn.close()
        self.assertEqual(self.engine.calls, [])

    def test_engine_failure_before_the_first_chunk_is_reported_as_400(self) -> None:
        def failing(req, ref_path, prompt_text):
            raise RuntimeError("model exploded")
            yield  # pragma: no cover

        self.engine.synthesize = failing  # type: ignore[method-assign]
        status, data = self.request("POST", "/tts", self.payload(), self.auth())
        self.assertEqual(status, 400)
        self.assertIn("model exploded", json.loads(data)["Exception"])


class ArgsTests(unittest.TestCase):
    base = [
        "--source-dir", "/s", "--voices-dir", "/v", "--work-dir", "/w", "--sample-ref", "/r.wav",
        "--sample-text", "t", "--version", "v2ProPlus", "--ready-file", "/ready",
    ]

    def test_defaults_are_loopback_dynamic_port_cpu(self) -> None:
        args = bridge.parse_args(self.base)
        self.assertEqual((args.host, args.port, args.device, args.half), ("127.0.0.1", 0, "cpu", False))

    def test_non_loopback_and_cpu_half_are_refused(self) -> None:
        with self.assertRaises(SystemExit):
            bridge.parse_args([*self.base, "--host", "0.0.0.0"])
        with self.assertRaises(SystemExit):
            bridge.parse_args([*self.base, "--half"])
        with self.assertRaises(SystemExit):
            bridge.parse_args([a for a in self.base if a != "--ready-file" and a != "/ready"])

    def test_jieba_fast_shim_pins_persistent_cache_dir(self) -> None:
        import builtins
        import os
        import types
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            cache_dir = Path(tmp) / "jieba-cache"
            fake_jieba = types.ModuleType("jieba")
            fake_jieba.dt = types.SimpleNamespace(initialized=False, tmp_dir=None)  # type: ignore[attr-defined]
            fake_posseg = types.ModuleType("jieba.posseg")
            fake_jieba.posseg = fake_posseg  # type: ignore[attr-defined]
            real_import = builtins.__import__

            def block_jieba_fast(name, *args, **kwargs):
                if name == "jieba_fast":
                    raise ImportError("no jieba_fast")
                return real_import(name, *args, **kwargs)

            saved_fast = sys.modules.pop("jieba_fast", None)
            saved_fast_posseg = sys.modules.pop("jieba_fast.posseg", None)
            try:
                with mock.patch.dict(
                    os.environ,
                    {"MOSS_JIEBA_CACHE_DIR": str(cache_dir)},
                    clear=False,
                ), mock.patch.dict(
                    sys.modules,
                    {"jieba": fake_jieba, "jieba.posseg": fake_posseg},
                ), mock.patch("builtins.__import__", side_effect=block_jieba_fast):
                    bridge.install_jieba_fast_shim()
                    self.assertIs(sys.modules["jieba_fast"], fake_jieba)
                    self.assertEqual(Path(fake_jieba.dt.tmp_dir), cache_dir)
                    self.assertTrue(cache_dir.is_dir())
            finally:
                if saved_fast is not None:
                    sys.modules["jieba_fast"] = saved_fast
                else:
                    sys.modules.pop("jieba_fast", None)
                if saved_fast_posseg is not None:
                    sys.modules["jieba_fast.posseg"] = saved_fast_posseg
                else:
                    sys.modules.pop("jieba_fast.posseg", None)

    def test_jieba_fast_shim_returns_early_when_real_jieba_fast_is_loaded_or_importable(self) -> None:
        import builtins
        import os
        import types
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            cache_dir = Path(tmp) / "unused-jieba-cache"
            real_fast = types.ModuleType("jieba_fast")
            fake_jieba = types.ModuleType("jieba")
            fake_jieba.dt = types.SimpleNamespace(initialized=False, tmp_dir=None)  # type: ignore[attr-defined]
            fake_posseg = types.ModuleType("jieba.posseg")
            fake_jieba.posseg = fake_posseg  # type: ignore[attr-defined]
            saved_fast = sys.modules.get("jieba_fast")
            saved_fast_posseg = sys.modules.get("jieba_fast.posseg")
            try:
                # 1) sys.modules 里已有真实 jieba_fast：直接提前返回，不覆盖成纯 Python jieba，也不建缓存目录
                with mock.patch.dict(
                    os.environ,
                    {"MOSS_JIEBA_CACHE_DIR": str(cache_dir)},
                    clear=False,
                ), mock.patch.dict(
                    sys.modules,
                    {"jieba_fast": real_fast, "jieba": fake_jieba, "jieba.posseg": fake_posseg},
                ):
                    bridge.install_jieba_fast_shim(cache_dir)
                    self.assertIs(sys.modules["jieba_fast"], real_fast)
                    self.assertIsNone(fake_jieba.dt.tmp_dir)
                    self.assertFalse(cache_dir.exists())

                # 2) sys.modules 尚未加载但环境可导入真实 jieba_fast：导入后提前返回，同样不覆盖、不设垫片缓存目录
                sys.modules.pop("jieba_fast", None)
                sys.modules.pop("jieba_fast.posseg", None)
                real_import = builtins.__import__

                def allow_real_fast(name, *args, **kwargs):
                    if name == "jieba_fast":
                        sys.modules["jieba_fast"] = real_fast
                        return real_fast
                    return real_import(name, *args, **kwargs)

                with mock.patch.dict(
                    os.environ,
                    {"MOSS_JIEBA_CACHE_DIR": str(cache_dir)},
                    clear=False,
                ), mock.patch.dict(
                    sys.modules,
                    {"jieba": fake_jieba, "jieba.posseg": fake_posseg},
                ), mock.patch("builtins.__import__", side_effect=allow_real_fast):
                    bridge.install_jieba_fast_shim(cache_dir)
                    self.assertIs(sys.modules["jieba_fast"], real_fast)
                    self.assertIsNone(fake_jieba.dt.tmp_dir)
                    self.assertFalse(cache_dir.exists())
            finally:
                if saved_fast is not None:
                    sys.modules["jieba_fast"] = saved_fast
                else:
                    sys.modules.pop("jieba_fast", None)
                if saved_fast_posseg is not None:
                    sys.modules["jieba_fast.posseg"] = saved_fast_posseg
                else:
                    sys.modules.pop("jieba_fast.posseg", None)


if __name__ == "__main__":
    unittest.main(verbosity=2)
