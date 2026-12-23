import array
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import fishsubs


def pcm(level: int, frames: int = 640) -> bytes:
    samples = array.array("h", [level]) * frames
    if sys.byteorder != "little":
        samples.byteswap()
    return samples.tobytes()


class PcmLevelTests(unittest.TestCase):
    def test_silence_has_zero_level(self):
        self.assertEqual(fishsubs.pcm_level(pcm(0)), 0.0)

    def test_full_scale_is_normalized(self):
        self.assertAlmostEqual(fishsubs.pcm_level(pcm(32767)), 1.0, places=3)

    def test_empty_audio_has_zero_level(self):
        self.assertEqual(fishsubs.pcm_level(b""), 0.0)


class UtteranceSegmenterTests(unittest.TestCase):
    def test_pause_commits_speech_and_preserves_pre_roll(self):
        segmenter = fishsubs.UtteranceSegmenter(silence_ms=200)
        leading_silence = [pcm(0) for _ in range(3)]
        for chunk in leading_silence:
            self.assertIsNone(segmenter.add(chunk))

        for _ in range(6):
            self.assertIsNone(segmenter.add(pcm(4000)))

        result = None
        for _ in range(5):
            result = segmenter.add(pcm(0))
        self.assertIsNotNone(result)
        self.assertEqual(len(result), (3 + 6 + 5) * fishsubs.CHUNK_BYTES)

    def test_continuous_speech_commits_at_maximum_duration(self):
        segmenter = fishsubs.UtteranceSegmenter(max_seconds=0.24)
        result = None
        for _ in range(6):
            result = segmenter.add(pcm(4000))
        self.assertIsNotNone(result)
        self.assertEqual(len(result), 6 * fishsubs.CHUNK_BYTES)

    def test_short_click_is_discarded(self):
        segmenter = fishsubs.UtteranceSegmenter(silence_ms=200)
        segmenter.add(pcm(4000))
        for _ in range(5):
            self.assertIsNone(segmenter.add(pcm(0)))
        self.assertIsNone(segmenter.flush())

    def test_loud_background_is_split_instead_of_growing_forever(self):
        segmenter = fishsubs.UtteranceSegmenter(max_seconds=1.0)
        result = None
        for _ in range(25):
            result = segmenter.add(pcm(4000))
        self.assertIsNotNone(result)
        self.assertLessEqual(len(result), 25 * fishsubs.CHUNK_BYTES)


class LocalWhisperTests(unittest.TestCase):
    def test_transcribe_joins_segments_and_passes_language_hint(self):
        import numpy as np

        class FakeModel:
            def __init__(self):
                self.kwargs = None

            def transcribe(self, samples, **kwargs):
                self.kwargs = kwargs
                self.sample_count = len(samples)
                segments = [SimpleNamespace(text=" Hello"), SimpleNamespace(text="world.")]
                return iter(segments), SimpleNamespace(language="ja")

        transcriber = object.__new__(fishsubs.LocalWhisperTranscriber)
        transcriber.np = np
        transcriber.model = FakeModel()
        audio = pcm(1000, frames=320)

        text, language = transcriber.transcribe(audio, "auto")

        self.assertEqual(text, "Hello world.")
        self.assertEqual(language, "ja")
        self.assertIsNone(transcriber.model.kwargs["language"])
        self.assertEqual(transcriber.model.sample_count, 320)
        self.assertTrue(transcriber.model.kwargs["vad_filter"])
        self.assertEqual(transcriber.model.kwargs["beam_size"], 1)

    def test_transcribe_uses_explicit_language(self):
        import numpy as np

        class FakeModel:
            def transcribe(self, samples, **kwargs):
                self.kwargs = kwargs
                return iter([SimpleNamespace(text="Bonjour")]), SimpleNamespace(language="fr")

        transcriber = object.__new__(fishsubs.LocalWhisperTranscriber)
        transcriber.np = np
        transcriber.model = FakeModel()
        text, _ = transcriber.transcribe(pcm(1000), "fr")
        self.assertEqual(text, "Bonjour")
        self.assertEqual(transcriber.model.kwargs["language"], "fr")


class CliTests(unittest.TestCase):
    def test_local_mode_defaults_to_multilingual_auto_detection(self):
        args = fishsubs.parse_args(["--stt", "local"])
        self.assertEqual(args.stt, "local")
        self.assertEqual(args.src, "auto")
        self.assertEqual(args.local_model, "small")

    def test_local_mode_does_not_require_fish_api_key(self):
        with (
            patch("fishsubs.load_api_key") as load_key,
            patch("fishsubs.Worker.run_sync", return_value=0),
        ):
            result = fishsubs.main(
                ["--stt", "local", "--translator", "none", "--no-overlay"]
            )
        self.assertEqual(result, 0)
        load_key.assert_not_called()


if __name__ == "__main__":
    unittest.main()
