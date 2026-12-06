#!/usr/bin/env python3
"""indextts_server.py 纯 Python 单元测试（无需 GPU / torch，支持 `python3 -I` 直接运行）。

覆盖：
1. `to_pcm16_mono_bytes` 浮点两类幅度域（归一化 [-1, 1] 放大 vs 上游 `infer_v2.py` 已乘 32767 的 int16 量级不二次放大）与静音段；
2. 模型版本 → 默认采样率映射（IndexTTS 2.0/2.5 → 22050 Hz，IndexTTS 1.x → 24000 Hz）及显式 `sample_rate` 属性优先；
3. `_load_model` 仅在 `indextts` 模块本身不存在时尝试旧版入口，缺少第三方依赖或模型初始化 `ImportError` 原样抛出；
4. `--host` 默认 `127.0.0.1`、非回环无 `--api-key` 安全警告、未给 `--ref-audio` / `--voices-dir` 直接报错不回落当前目录。
"""

from __future__ import annotations

import struct
import sys
import tempfile
import types
import unittest
from array import array
from pathlib import Path
from unittest import mock

SCRIPT_DIR = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import indextts_server as bridge  # noqa: E402

try:
    import numpy as np  # type: ignore[import-not-found]
except ModuleNotFoundError:
    np = None  # type: ignore[assignment]


def unpack_i16(raw: bytes) -> list[int]:
    assert len(raw) % 2 == 0
    count = len(raw) // 2
    return list(struct.unpack(f"<{count}h", raw)) if count else []


class FakeTensor:
    """模拟 PyTorch Tensor 的 `.detach().cpu().numpy()` 调用链（无需安装 torch）。"""

    def __init__(self, payload):
        self._payload = payload

    def detach(self) -> "FakeTensor":
        return self

    def cpu(self) -> "FakeTensor":
        return self

    def numpy(self):
        return self._payload


class PcmQuantizationTests(unittest.TestCase):
    def _assert_quantization_cases(self, make_f32):
        # 1) 归一化 [-1, 1] 浮点（峰值 <= 1.5）：正常乘 32767 放大
        norm = make_f32([-1.0, -0.5, 0.0, 0.5, 1.0])
        norm_pcm = unpack_i16(bridge.to_pcm16_mono_bytes(norm))
        self.assertEqual(norm_pcm, [-32767, -16384, 0, 16384, 32767])

        # 2) 上游 indextts/infer_v2.py 流式块已执行 clamp(32767 * wav, -32767, 32767)（峰值 > 1.5 的 float）：
        #    绝不能二次乘 32767 削顶爆音，直接按 int16 幅度域限幅取整
        prescaled = make_f32([-24000.0, -3210.4, 0.0, 12345.6, 32767.0])
        prescaled_pcm = unpack_i16(bridge.to_pcm16_mono_bytes(FakeTensor(prescaled)))
        self.assertEqual(prescaled_pcm, [-24000, -3210, 0, 12346, 32767])

        # 越界峰值仍安全钳制在 [-32768, 32767]
        over = make_f32([-40000.0, 40000.0])
        self.assertEqual(unpack_i16(bridge.to_pcm16_mono_bytes(over)), [-32768, 32767])

        # 3) 全零浮点静音段（如 interval_silence）：保持全 0 静音
        silence = make_f32([0.0] * 64)
        self.assertEqual(unpack_i16(bridge.to_pcm16_mono_bytes(silence)), [0] * 64)

    def test_stdlib_float_scales_and_silence(self) -> None:
        with mock.patch.dict(sys.modules, {"numpy": None}):
            self._assert_quantization_cases(lambda vals: array("f", vals))
            # 双声道 (2, N) 预放大浮点混音
            stereo_prescaled = [[-10000.0, 10000.0, 4000.0, -4000.0], [-20000.0, 20000.0, 8000.0, -8000.0]]
            self.assertEqual(
                unpack_i16(bridge.to_pcm16_mono_bytes(stereo_prescaled)),
                [-15000, 15000, 6000, -6000],
            )

    def test_numpy_float_scales_and_silence_when_available(self) -> None:
        if np is None:
            # 裸标准库环境（无 numpy）已由 test_stdlib_float_scales_and_silence 覆盖；
            # 安装了 numpy 的环境（含 N 卡生产环境与 uv --with numpy）额外实跑真实 ndarray 路径
            return
        self._assert_quantization_cases(lambda vals: np.asarray(vals, dtype=np.float32))
        stereo = np.asarray(
            [[-10000.0, 10000.0, 4000.0, -4000.0], [-20000.0, 20000.0, 8000.0, -8000.0]],
            dtype=np.float32,
        )
        self.assertEqual(unpack_i16(bridge.to_pcm16_mono_bytes(stereo)), [-15000, 15000, 6000, -6000])
        silence_2d = np.zeros((1, 2205), dtype=np.float32)
        self.assertEqual(unpack_i16(bridge.to_pcm16_mono_bytes(silence_2d)), [0] * 2205)


class SampleRateAndLoaderTests(unittest.TestCase):
    def test_variant_sample_rate_mapping_and_explicit_attribute_override(self) -> None:
        self.assertEqual(bridge.default_sample_rate_for_variant("indextts.infer_v2_5.IndexTTS2"), 22050)
        self.assertEqual(bridge.default_sample_rate_for_variant("indextts.infer_v2.IndexTTS2"), 22050)
        self.assertEqual(bridge.default_sample_rate_for_variant("IndexTTS2"), 22050)
        self.assertEqual(bridge.default_sample_rate_for_variant("indextts.infer.IndexTTS"), 24000)
        self.assertEqual(bridge.default_sample_rate_for_variant("IndexTTS"), 24000)

        class NoSampleRateAttrModel:
            pass

        class ExplicitSampleRateModel:
            sample_rate = 32000

        self.assertEqual(
            bridge.resolve_default_sample_rate(NoSampleRateAttrModel(), "indextts.infer_v2.IndexTTS2"),
            22050,
        )
        self.assertEqual(
            bridge.resolve_default_sample_rate(NoSampleRateAttrModel(), "indextts.infer.IndexTTS"),
            24000,
        )
        self.assertEqual(
            bridge.resolve_default_sample_rate(ExplicitSampleRateModel(), "indextts.infer_v2.IndexTTS2"),
            32000,
        )

    def test_engine_falls_back_when_newer_entry_missing_and_streams_22050_v2_chunks(self) -> None:
        pkg = types.ModuleType("indextts")
        pkg.__path__ = []  # mark as package so missing submodule raises name="indextts.infer_v2_5"
        v2_mod = types.ModuleType("indextts.infer_v2")

        class FakeIndexTTS2:
            def __init__(self, cfg_path: str, model_dir: str, use_fp16: bool = True) -> None:
                self.cfg_path = cfg_path
                self.model_dir = model_dir
                self.use_fp16 = use_fp16

            def infer(self, spk_audio_prompt: str, text: str, output_path=None, stream_return: bool = False):
                assert stream_return is True
                yield FakeTensor(array("f", [-12000.0, 0.0, 12000.0]))

        v2_mod.IndexTTS2 = FakeIndexTTS2  # type: ignore[attr-defined]

        with mock.patch.dict(
            sys.modules,
            {"indextts": pkg, "indextts.infer_v2": v2_mod},
            clear=False,
        ):
            sys.modules.pop("indextts.infer_v2_5", None)
            engine = bridge.IndexTtsEngine(Path("/tmp/models"), Path("/tmp/models/config.yaml"), fp16=True)
            self.assertEqual(engine.variant, "indextts.infer_v2.IndexTTS2")
            self.assertEqual(engine.default_sr, 22050)
            chunks = list(engine.synthesize_chunks("你好", Path("/tmp/ref.wav")))
            self.assertEqual(len(chunks), 1)
            sr, pcm = chunks[0]
            self.assertEqual(sr, 22050)
            self.assertEqual(unpack_i16(pcm), [-12000, 0, 12000])

    def test_v25_passes_required_language_and_receives_pcm(self) -> None:
        class FakeIndexTTS25:
            def infer(self, spk_audio_prompt, text, output_path, lang, stream_return=False):
                self.call = (spk_audio_prompt, text, output_path, lang, stream_return)
                yield 22050, FakeTensor(array("f", [-12000.0, 0.0, 12000.0]))

        model = FakeIndexTTS25()
        with mock.patch.object(bridge.IndexTtsEngine, "_load_model", return_value=(model, "indextts.infer_v2_5.IndexTTS2")):
            engine = bridge.IndexTtsEngine(Path("checkpoints"), Path("config.yaml"))
        chunks = list(engine.synthesize_chunks("MOSS 你好", Path("voice.wav")))
        self.assertEqual(model.call, ("voice.wav", "MOSS 你好", None, "zhen", True))
        self.assertEqual(unpack_i16(chunks[0][1]), [-12000, 0, 12000])
        self.assertEqual(bridge.resolve_v25_language("Hola", "ES"), "es")
        self.assertEqual(bridge.resolve_v25_language("こんにちは", "auto"), "ja")

    def test_load_model_does_not_swallow_missing_dependency_import_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            pkg_dir = Path(tmp) / "indextts"
            pkg_dir.mkdir()
            (pkg_dir / "__init__.py").write_text("", encoding="utf-8")
            # infer_v2.py 本身存在，但内部 import 缺失的第三方依赖包
            (pkg_dir / "infer_v2.py").write_text(
                "import moss_missing_third_party_dep_xyz\nclass IndexTTS2:\n    pass\n",
                encoding="utf-8",
            )
            saved_modules = {k: v for k, v in sys.modules.items() if k == "indextts" or k.startswith("indextts.")}
            for k in list(saved_modules):
                sys.modules.pop(k, None)
            sys.path.insert(0, tmp)
            try:
                with self.assertRaises(ModuleNotFoundError) as ctx:
                    bridge.IndexTtsEngine._load_model(Path(tmp), Path(tmp) / "config.yaml", True)
                self.assertEqual(ctx.exception.name, "moss_missing_third_party_dep_xyz")
            finally:
                sys.path.remove(tmp)
                for k in [k for k in sys.modules if k == "indextts" or k.startswith("indextts.")]:
                    sys.modules.pop(k, None)
                sys.modules.update(saved_modules)

        # 模型 __init__ 内部抛出的 ImportError 同样原样透传，不伪报“未找到 indextts 包”
        pkg = types.ModuleType("indextts")
        pkg.__path__ = []
        v2_mod = types.ModuleType("indextts.infer_v2")

        class BrokenInitIndexTTS2:
            def __init__(self, cfg_path: str, model_dir: str, use_fp16: bool = True) -> None:
                raise ImportError("missing custom cuda kernel dependency")

        v2_mod.IndexTTS2 = BrokenInitIndexTTS2  # type: ignore[attr-defined]
        with mock.patch.dict(sys.modules, {"indextts": pkg, "indextts.infer_v2": v2_mod}, clear=False):
            sys.modules.pop("indextts.infer_v2_5", None)
            with self.assertRaisesRegex(ImportError, "missing custom cuda kernel dependency"):
                bridge.IndexTtsEngine._load_model(Path("/tmp/m"), Path("/tmp/m/config.yaml"), True)


class BindHostAndAudioPathGuardTests(unittest.TestCase):
    def test_default_host_is_loopback_and_lan_without_key_warns(self) -> None:
        with mock.patch.dict("os.environ", {}, clear=False):
            args = bridge.parse_args([])
        self.assertEqual(args.host, "127.0.0.1")

        self.assertTrue(bridge.is_loopback_bind_host("127.0.0.1"))
        self.assertTrue(bridge.is_loopback_bind_host("localhost"))
        self.assertTrue(bridge.is_loopback_bind_host("::1"))
        self.assertFalse(bridge.is_loopback_bind_host("0.0.0.0"))
        self.assertFalse(bridge.is_loopback_bind_host("10.0.0.2"))

        self.assertIsNone(bridge.check_lan_exposure_warning("127.0.0.1", ""))
        self.assertIsNone(bridge.check_lan_exposure_warning("0.0.0.0", "secret-token"))

        warn_any = bridge.check_lan_exposure_warning("0.0.0.0", "")
        self.assertIsNotNone(warn_any)
        assert warn_any is not None
        self.assertIn("安全警告", warn_any)
        self.assertIn("局域网", warn_any)
        self.assertIn("--api-key", warn_any)

        warn_lan = bridge.check_lan_exposure_warning("10.0.0.2", "   ")
        self.assertIsNotNone(warn_lan)

    def test_startup_requires_ref_audio_or_voices_dir_and_never_falls_back_to_cwd(self) -> None:
        with self.assertRaisesRegex(ValueError, "--ref-audio.*--voices-dir"):
            bridge.resolve_startup_audio_paths("", "")

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            wav_file = tmp_path / "prompt.wav"
            wav_file.write_bytes(bridge.build_streaming_wav_header(22050) + b"\x00\x00" * 100)

            default_ref, voices_root = bridge.resolve_startup_audio_paths(str(wav_file), "")
            self.assertEqual(default_ref, wav_file.resolve())
            self.assertEqual(voices_root, tmp_path.resolve())

            only_dir_ref, only_dir_root = bridge.resolve_startup_audio_paths("", str(tmp_path))
            self.assertIsNone(only_dir_ref)
            self.assertEqual(only_dir_root, tmp_path.resolve())

            # 自带 voices/ 干声目录存在时自动挂载（优先 xiaoxiao.wav 作 default），且兼容 `voices/xxx.wav` 前缀映射
            bundled = tmp_path / "voices"
            bundled.mkdir()
            yunxi = bundled / "yunxi.wav"
            xiaoxiao = bundled / "xiaoxiao.wav"
            yunxi.write_bytes(bridge.build_streaming_wav_header(24000) + b"\x00\x00" * 100)
            xiaoxiao.write_bytes(bridge.build_streaming_wav_header(24000) + b"\x00\x00" * 100)

            auto_ref, auto_root = bridge.resolve_startup_audio_paths("", "", bundled_voices_dir=bundled)
            self.assertEqual(auto_ref, xiaoxiao.resolve())
            self.assertEqual(auto_root, bundled.resolve())
            self.assertEqual(bridge.resolve_ref_audio("default", auto_ref, auto_root), xiaoxiao.resolve())
            self.assertEqual(bridge.resolve_ref_audio("yunxi.wav", auto_ref, auto_root), yunxi.resolve())
            self.assertEqual(bridge.resolve_ref_audio("voices/yunxi.wav", auto_ref, auto_root), yunxi.resolve())
            with self.assertRaises(PermissionError):
                bridge.resolve_ref_audio("../prompt.wav", auto_ref, auto_root)

    def test_configure_runtime_caches_sets_headless_mpl_and_jieba_dir(self) -> None:
        import os

        with tempfile.TemporaryDirectory() as tmp:
            cache_root = Path(tmp) / "cache"
            fake_jieba = types.ModuleType("jieba")
            fake_jieba.dt = types.SimpleNamespace(initialized=False, tmp_dir=None)  # type: ignore[attr-defined]
            with mock.patch.dict(
                "os.environ",
                {"MPLBACKEND": "", "MPLCONFIGDIR": "", "MOSS_JIEBA_CACHE_DIR": ""},
                clear=False,
            ), mock.patch.dict(sys.modules, {"jieba": fake_jieba}):
                os.environ.pop("MPLBACKEND", None)
                bridge.configure_runtime_caches(cache_root)
                self.assertEqual(os.environ.get("MPLBACKEND"), "Agg")
                self.assertEqual(Path(os.environ["MPLCONFIGDIR"]), cache_root / "mpl")
                self.assertTrue((cache_root / "mpl").is_dir())
                self.assertEqual(Path(fake_jieba.dt.tmp_dir), cache_root / "jieba")
                self.assertTrue((cache_root / "jieba").is_dir())


if __name__ == "__main__":
    unittest.main(verbosity=2)
