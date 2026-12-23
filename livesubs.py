#!/usr/bin/env python3
"""Live multilingual subtitles for audio playing on Linux (PipeWire).

Audio path:
    system output (parec) -> Fish Audio or local faster-whisper STT
    -> local/Google translation -> GTK4 layer-shell overlay (or console).

Run with --help for options.
"""
from __future__ import annotations

import argparse
import array
import asyncio
import contextlib
import http.client
import json
import math
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.parse
from collections import deque
from pathlib import Path

import msgpack
import websockets
from websockets.exceptions import ConnectionClosed, InvalidStatus

FISH_URL = "wss://api.fish.audio/v1/asr/realtime"
FISH_MODEL = "transcribe-stream-2"
DEFAULT_LOCAL_MODEL = "small"
SAMPLE_RATE = 16000
CHUNK_MS = 40
CHUNK_BYTES = SAMPLE_RATE * 2 * CHUNK_MS // 1000  # 1280 bytes = 40 ms of s16le mono
MIN_TRANSLATE_INTERVAL = 0.8  # seconds between draft translations (final lines skip this)
DEFAULT_KEY_FILE = Path.home() / ".config" / "livesubs.env"
SPEAKER_TAG_RE = re.compile(r"<\|[^|]*\|>")


def log(msg: str) -> None:
    print(f"[livesubs] {msg}", file=sys.stderr, flush=True)


def clean_text(text: str) -> str:
    text = SPEAKER_TAG_RE.sub("", text or "")
    return re.sub(r"\s+", " ", text).strip()


class FatalError(Exception):
    """Unrecoverable problem: stop and tell the user."""


class RetryError(Exception):
    """Temporary problem: wait and reconnect."""


# --------------------------------------------------------------------------- #
# Local speech-to-text
# --------------------------------------------------------------------------- #

def pcm_level(chunk: bytes) -> float:
    """Return the normalized RMS level of a signed 16-bit little-endian PCM chunk."""
    samples = array.array("h")
    samples.frombytes(chunk)
    if not samples:
        return 0.0
    if sys.byteorder != "little":
        samples.byteswap()
    rms = math.sqrt(sum(sample * sample for sample in samples) / len(samples))
    return rms / 32768.0


class UtteranceSegmenter:
    """Split a PCM stream at pauses, with a hard limit for continuous speech."""

    def __init__(
        self,
        silence_ms: int = 700,
        max_seconds: float = 12.0,
        threshold: float = 0.01,
    ):
        self.threshold = max(0.0001, min(1.0, threshold))
        self.silence_frames = max(1, round(silence_ms / CHUNK_MS))
        self.max_frames = max(1, round(max_seconds * 1000 / CHUNK_MS))
        self.min_speech_frames = max(1, round(200 / CHUNK_MS))
        self._pre_roll = deque(maxlen=max(1, round(200 / CHUNK_MS)))
        self._frames: list[bytes] = []
        self._silent_frames = 0
        self._speech_frames = 0

    def _reset(self) -> None:
        self._frames = []
        self._silent_frames = 0
        self._speech_frames = 0

    def add(self, chunk: bytes) -> bytes | None:
        """Add one PCM frame and return a completed utterance, if one is ready."""
        is_speech = pcm_level(chunk) >= self.threshold
        if not self._frames:
            if not is_speech:
                self._pre_roll.append(chunk)
                return None
            self._frames.extend(self._pre_roll)
            self._pre_roll.clear()

        self._frames.append(chunk)
        if is_speech:
            self._speech_frames += 1
            self._silent_frames = 0
        else:
            self._silent_frames += 1

        enough_speech = self._speech_frames >= self.min_speech_frames
        at_limit = len(self._frames) >= self.max_frames
        if enough_speech and (self._silent_frames >= self.silence_frames or at_limit):
            return self.flush()
        if at_limit:
            # Do not let a stream of short noises grow the buffer indefinitely.
            self._reset()
        return None

    def flush(self) -> bytes | None:
        """Return buffered speech, discarding clicks shorter than 200 ms."""
        audio = b"".join(self._frames) if self._speech_frames >= self.min_speech_frames else None
        self._reset()
        return audio


class LocalWhisperTranscriber:
    """Multilingual offline transcription with faster-whisper on the CPU."""

    def __init__(self, model_name: str, threads: int):
        try:
            import numpy as np
            from faster_whisper import WhisperModel
        except ImportError as exc:
            raise FatalError(
                "local STT requires faster-whisper and numpy; install them with "
                "'uv pip install --python .venv/bin/python -r requirements-local.txt'"
            ) from exc

        self.np = np
        self.model = WhisperModel(
            model_name,
            device="cpu",
            compute_type="int8",
            cpu_threads=max(1, threads),
        )

    def transcribe(self, audio: bytes, language: str) -> tuple[str, str | None]:
        samples = self.np.frombuffer(audio, dtype=self.np.int16).astype(self.np.float32) / 32768.0
        segments, info = self.model.transcribe(
            samples,
            language=None if language == "auto" else language,
            beam_size=1,
            condition_on_previous_text=False,
            vad_filter=True,
        )
        text = clean_text(" ".join(segment.text for segment in segments))
        return text, getattr(info, "language", None)


# --------------------------------------------------------------------------- #
# API key
# --------------------------------------------------------------------------- #

def _key_from_file(path: Path) -> str | None:
    try:
        content = path.read_text()
    except OSError:
        return None
    for raw in content.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export "):].strip()
        if "=" in line:
            name, _, value = line.partition("=")
            if name.strip() not in ("FISH_API_KEY", "FISH_AUDIO_API_KEY"):
                continue
            value = value.strip()
        else:
            value = line
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1].strip()
        if value:
            return value
    return None


def load_api_key(key_file: str | None) -> str | None:
    candidates: list[Path] = []
    if key_file:
        candidates.append(Path(key_file).expanduser())
    for path in candidates:
        key = _key_from_file(path)
        if key:
            return key
    env_key = os.environ.get("FISH_API_KEY", "").strip()
    if env_key:
        return env_key
    for path in (
        DEFAULT_KEY_FILE,
        Path.home() / ".config" / "fish-subtitles.env",  # pre-LiveSubs config
        Path.home() / ".config" / "fish-audio.env",
    ):
        key = _key_from_file(path)
        if key:
            return key
    return None


# --------------------------------------------------------------------------- #
# Translation
# --------------------------------------------------------------------------- #

class TranslationRateLimited(Exception):
    def __init__(self, retry_after: float | None = None):
        super().__init__("translation service rate-limited the requests")
        self.retry_after = retry_after


MODEL_DIR = Path(__file__).resolve().parent / "models" / "ja_en"


class GoogleTranslator:
    """Free Google Translate web endpoints, rotating hosts on HTTP 429.

    The public hosts have separate rate limits, so when one answers 429 the
    next is tried; each host backs off for a while. Thread-safe.
    """

    HOSTS = (
        ("clients5.google.com", "clients5"),
        ("translate.googleapis.com", "single"),
        ("translate.google.com", "single"),
    )

    def __init__(self, timeout: float = 8.0):
        self.timeout = timeout
        self._conns: dict[str, http.client.HTTPSConnection] = {}
        self._cooldown: dict[str, float] = {}
        self._lock = threading.Lock()

    def _reset(self, host: str) -> None:
        conn = self._conns.pop(host, None)
        if conn is not None:
            with contextlib.suppress(Exception):
                conn.close()

    @staticmethod
    def _parse_clients5(body: str) -> str:
        data = json.loads(body)
        if not data:
            return ""
        if isinstance(data[0], str):
            return data[0].strip()
        parts = []
        for seg in data:
            if isinstance(seg, list) and seg and isinstance(seg[0], str):
                parts.append(seg[0])
        return "".join(parts).strip()

    @staticmethod
    def _parse_single(body: str) -> str:
        data = json.loads(body)
        return "".join(seg[0] for seg in data[0] if seg and seg[0]).strip()

    def _request(self, host: str, kind: str, text: str, src: str, dst: str) -> str:
        conn = self._conns.get(host)
        if conn is None:
            conn = http.client.HTTPSConnection(host, timeout=self.timeout)
            self._conns[host] = conn
        if kind == "clients5":
            params = urllib.parse.urlencode(
                {"client": "dict-chrome-ex", "sl": src, "tl": dst, "q": text}
            )
            path = "/translate_a/t?" + params
        else:
            params = urllib.parse.urlencode(
                {"client": "gtx", "sl": src, "tl": dst, "dt": "t", "q": text}
            )
            path = "/translate_a/single?" + params
        conn.request(
            "GET",
            path,
            headers={
                "User-Agent": (
                    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
                    "(KHTML, like Gecko) Chrome/142.0 Safari/537.36"
                ),
                "Accept-Encoding": "identity",
                "Connection": "keep-alive",
            },
        )
        resp = conn.getresponse()
        body = resp.read()
        if resp.status == 429:
            retry = resp.getheader("Retry-After")
            self._reset(host)
            retry_after = None
            with contextlib.suppress(Exception):
                retry_after = float(retry) if retry else None
            self._cooldown[host] = time.monotonic() + max(retry_after or 0.0, 60.0)
            raise TranslationRateLimited(retry_after)
        if resp.status != 200:
            self._reset(host)
            raise RuntimeError(f"Google Translate ({host}) HTTP {resp.status}")
        parser = self._parse_clients5 if kind == "clients5" else self._parse_single
        return parser(body.decode("utf-8", "replace"))

    def translate(self, text: str, src: str, dst: str) -> str:
        with self._lock:
            now = time.monotonic()
            for host, kind in self.HOSTS:
                if self._cooldown.get(host, 0.0) > now:
                    continue
                try:
                    try:
                        return self._request(host, kind, text, src, dst)
                    except TranslationRateLimited:
                        raise
                    except (http.client.HTTPException, OSError):
                        # keep-alive connection closed by server or network blip
                        self._reset(host)
                        return self._request(host, kind, text, src, dst)
                except TranslationRateLimited:
                    continue
                except Exception as exc:
                    log(f"translation failed via {host}: {exc}")
                    continue
            wait = [t - now for t in self._cooldown.values() if t > now]
            raise TranslationRateLimited(min(wait) if wait else None)


def google_translate(text: str, src: str, dst: str) -> str:
    """Convenience wrapper used by tests and the demo path."""
    return GoogleTranslator().translate(text, src, dst)


def looks_japanese(text: str) -> bool:
    """True when the text contains kana (a reliable sign of Japanese)."""
    return any(
        "\u3040" <= ch <= "\u30ff" or "\u31f0" <= ch <= "\u31ff" or "\uff66" <= ch <= "\uff9f"
        for ch in text
    )


class ArgosTranslator:
    """Local Japanese->English translation using an Argos/OpenNMT model.

    Uses only ctranslate2 + sentencepiece (no torch/argostranslate) with the
    extracted model files in models/ja_en/.
    """

    def __init__(self, model_dir: Path, threads: int = 4):
        import ctranslate2
        import sentencepiece as spm

        self.sp = spm.SentencePieceProcessor(model_file=str(model_dir / "sentencepiece.model"))
        self.engine = ctranslate2.Translator(
            str(model_dir / "model"),
            device="cpu",
            compute_type="int8",
            intra_threads=threads,
        )
        self._lock = threading.Lock()

    @staticmethod
    def load(model_dir: Path) -> "ArgosTranslator | None":
        if not (model_dir / "model" / "model.bin").exists() or not (
            model_dir / "sentencepiece.model"
        ).exists():
            return None
        try:
            return ArgosTranslator(model_dir)
        except Exception as exc:
            log(f"local translator not loaded ({model_dir}): {exc}")
            return None

    def translate(self, text: str, src: str, dst: str) -> str:
        if dst != "en":
            return ""
        with self._lock:
            tokens = self.sp.encode(text, out_type=str)
            if not tokens:
                return ""
            results = self.engine.translate_batch(
                [tokens], beam_size=2, max_decoding_length=160
            )
            out_tokens = results[0].hypotheses[0] if results and results[0].hypotheses else []
            out = self.sp.decode(out_tokens).strip()
            if not out or set(out) <= {"⁇", "?", " "}:
                return ""
            out = re.sub(r"(?<=[.!?])(?=[A-Z])", " ", out)
            return re.sub(r"\s+", " ", out).strip()


# --------------------------------------------------------------------------- #
# Presenters
# --------------------------------------------------------------------------- #

class ConsolePresenter:
    def __init__(self, src: str, dst: str, show_source: bool = True):
        self.src = "SRC" if src == "auto" else src.upper()
        self.dst = dst.upper()
        self.show_source = show_source
        self.last: tuple[str, str] | None = None

    def update(self, source: str, translation: str) -> None:
        pair = (source, translation)
        if pair == self.last:
            return
        self.last = pair
        if self.show_source and source:
            print(f"{self.src}: {source}", flush=True)
        if translation:
            print(f"{self.dst}: {translation}", flush=True)

    def clear(self) -> None:
        if self.last is not None:
            self.last = None
            print("", flush=True)


# --------------------------------------------------------------------------- #
# Worker: audio capture + STT + translation + clear timer
# --------------------------------------------------------------------------- #

class Worker:
    def __init__(self, args, presenter=None, on_finished=None):
        self.args = args
        self.presenter = presenter
        self.on_finished = on_finished
        self.show_source = args.show_source
        self.key = getattr(args, "_key", None)
        self.src = args.src
        self.dst = args.dst
        self.exit_code = 0

        self.loop: asyncio.AbstractEventLoop | None = None
        self.thread: threading.Thread | None = None
        self.stop_event: asyncio.Event | None = None
        self.translate_event: asyncio.Event | None = None

        self.pending_text = ""
        self.pending_final = False
        self.current_turn_index: int | None = None
        self.current_translation = ""
        self.translation_cache: dict[str, str] = {}
        self.last_presented: tuple[str, str] | None = None
        self.last_text_time = 0.0

        self.google: GoogleTranslator | None = None
        self.local: ArgosTranslator | None = None
        self.whisper: LocalWhisperTranscriber | None = None
        choice = getattr(args, "translator", "auto")
        if choice in ("auto", "google"):
            self.google = GoogleTranslator()
        if choice in ("auto", "local"):
            self.local = ArgosTranslator.load(MODEL_DIR)
            if choice == "local" and self.local is None:
                log("local translator requested but models/ja_en was not found")
        self._retry_scheduled = False
        self._recent_ja = False

    # -- lifecycle ----------------------------------------------------------

    def start(self) -> None:
        self.thread = threading.Thread(target=self._run_thread, name="livesubs-worker", daemon=True)
        self.thread.start()

    def _run_thread(self) -> None:
        self.run_sync()
        if self.on_finished:
            with contextlib.suppress(Exception):
                self.on_finished()

    def run_sync(self) -> int:
        self.loop = asyncio.new_event_loop()
        asyncio.set_event_loop(self.loop)
        try:
            self.loop.run_until_complete(self._main())
        except Exception as exc:  # unexpected bug: show it, do not hang the overlay
            log(f"unexpected error: {type(exc).__name__}: {exc}")
            self.exit_code = 1
        finally:
            with contextlib.suppress(Exception):
                self.loop.close()
            self.loop = None
        return self.exit_code

    def stop(self) -> None:
        loop, event = self.loop, self.stop_event
        if loop is not None and event is not None:
            with contextlib.suppress(RuntimeError):
                loop.call_soon_threadsafe(event.set)

    # -- main coroutine ------------------------------------------------------

    async def _main(self) -> None:
        self.stop_event = asyncio.Event()
        self.translate_event = asyncio.Event()
        helpers = [
            asyncio.create_task(self._translator_loop()),
            asyncio.create_task(self._clear_loop()),
        ]
        try:
            if self.args.demo:
                await self._demo()
            else:
                await self._session_loop()
        finally:
            for task in helpers:
                task.cancel()
            await asyncio.gather(*helpers, return_exceptions=True)

    async def _sleep_or_stop(self, seconds: float) -> bool:
        """Sleep; return False if stop was requested during the wait."""
        assert self.stop_event is not None
        try:
            await asyncio.wait_for(self.stop_event.wait(), timeout=seconds)
            return False
        except asyncio.TimeoutError:
            return True

    # -- Speech-to-text sessions ---------------------------------------------

    async def _session_loop(self) -> None:
        delay = 1.0
        while not self.stop_event.is_set():
            try:
                await self._one_session()
                break
            except FatalError as exc:
                log(str(exc))
                self.exit_code = 1
                break
            except RetryError as exc:
                log(str(exc))
            except Exception as exc:
                log(f"connection problem: {type(exc).__name__}: {exc}")
            if not await self._sleep_or_stop(delay):
                break
            delay = min(delay * 2, 15.0)

    def _config(self) -> dict:
        mode = getattr(self.args, "turn_mode", "vad")
        if mode == "auto":
            turn_detection = {"mode": "auto", "eager": True}
        else:
            silence_ms = int(getattr(self.args, "silence_ms", 700))
            silence_ms = max(300, min(60000, silence_ms))
            turn_detection = {"mode": "vad", "silence_timeout_ms": silence_ms}
        config = {
            "type": "config",
            "audio": {"format": "pcm_s16le", "sample_rate": SAMPLE_RATE, "channels": 1},
            "turn_detection": turn_detection,
            "results": {
                "drafts": True,
                "diarize": False,
                "tag_audio_events": False,
                "verbatim": False,
            },
        }
        # No language hint = Fish auto-detects the spoken language.
        if self.src != "auto":
            config["language_hints"] = [self.src]
        return config

    async def _one_session(self) -> None:
        if getattr(self.args, "stt", "fish") == "local":
            await self._local_session()
        else:
            await self._fish_session()

    async def _fish_session(self) -> None:
        headers = {"Authorization": f"Bearer {self.key}", "model": self.args.model}
        try:
            ws = await websockets.connect(
                FISH_URL,
                additional_headers=headers,
                max_size=None,
                close_timeout=2,
                ping_interval=20,
                ping_timeout=20,
            )
        except InvalidStatus as exc:
            status = exc.response.status_code
            body = (exc.response.body or b"").decode("utf-8", "replace")
            detail = ""
            with contextlib.suppress(Exception):
                detail = json.loads(body).get("message", "")
            if status == 401:
                raise FatalError("Fish Audio rejected the API key (HTTP 401). Check FISH_API_KEY.")
            if status == 402:
                raise FatalError("Fish Audio reports insufficient balance or a key spend limit (HTTP 402).")
            if status == 403:
                raise FatalError(
                    "Fish Audio refused the key (HTTP 403): "
                    + (detail or "the key needs the stt:write scope.")
                )
            if status in (429, 500, 502, 503, 504):
                raise RetryError(f"Fish Audio busy (HTTP {status})" + (f": {detail}" if detail else ""))
            raise FatalError(f"Fish Audio refused the connection (HTTP {status}): {detail or body[:200]}")
        except OSError as exc:
            raise RetryError(f"cannot reach Fish Audio: {exc}")

        assert self.stop_event is not None
        async with ws:
            await ws.send(msgpack.packb(self._config()))
            audio_task: asyncio.Task | None = None
            stop_task = asyncio.create_task(self.stop_event.wait())
            try:
                while True:
                    recv_task = asyncio.create_task(ws.recv())
                    done, _ = await asyncio.wait(
                        {recv_task, stop_task}, return_when=asyncio.FIRST_COMPLETED
                    )
                    if stop_task in done:
                        recv_task.cancel()
                        await asyncio.gather(recv_task, return_exceptions=True)
                        await self._say_goodbye(ws)
                        return

                    raw = recv_task.result()
                    if isinstance(raw, str):
                        log("ignoring unexpected text frame from server")
                        continue
                    try:
                        msg = msgpack.unpackb(raw, raw=False, strict_map_key=False)
                    except Exception as exc:
                        log(f"could not decode server message: {exc}")
                        continue

                    mtype = msg.get("type")
                    if mtype == "session_started":
                        model = (msg.get("config") or {}).get("model", self.args.model)
                        log(f"Fish Audio session started ({model})")
                        if audio_task is None:
                            audio_task = asyncio.create_task(self._audio_sender(ws))
                    elif mtype in ("draft", "eager_end_of_turn"):
                        text = clean_text(msg.get("text", ""))
                        if text:
                            self._on_text(
                                text,
                                msg.get("turn_index"),
                                final=(mtype == "eager_end_of_turn"),
                            )
                    elif mtype == "committed":
                        text = clean_text(msg.get("text", ""))
                        if self.args.verbose:
                            log(
                                f"committed [{msg.get('reason', '?')}, "
                                f"lang={msg.get('language_code') or '?'}]: {text}"
                            )
                        if text:
                            self._on_text(text, msg.get("turn_index"), final=True)
                    elif mtype == "error":
                        err_type = msg.get("error_type", "?")
                        message = msg.get("message", "")
                        if msg.get("recoverable", True) is False:
                            if err_type in ("invalid_config", "unsupported_audio", "frame_too_large"):
                                raise FatalError(
                                    f"Fish Audio rejected the setup ({err_type}): {message}"
                                )
                            log(f"Fish Audio error ({err_type}): {message} -- reconnecting")
                            return
                        log(f"Fish Audio warning ({err_type}): {message}")
                    elif mtype == "session_done":
                        stats = msg.get("stats") or {}
                        log(
                            "Fish Audio session finished: "
                            f"{stats.get('audio_ms', 0)} ms of audio, {stats.get('turns', 0)} turns"
                        )
                    elif mtype in (
                        "speech_start",
                        "user_turn_taken",
                        "user_backchannel",
                        "turn_resumed",
                        "vad",
                        "eot_prob",
                        "progress",
                    ):
                        pass  # not needed for subtitles
                    elif self.args.verbose:
                        log(f"event: {mtype}")
            finally:
                stop_task.cancel()
                with contextlib.suppress(Exception):
                    await stop_task
                if audio_task is not None:
                    audio_task.cancel()
                    with contextlib.suppress(Exception):
                        await audio_task

    async def _get_local_transcriber(self) -> LocalWhisperTranscriber:
        if self.whisper is None:
            model_name = self.args.local_model
            log(f"loading local Whisper model '{model_name}' (the first run may download it)")
            try:
                self.whisper = await asyncio.to_thread(
                    LocalWhisperTranscriber, model_name, self.args.local_threads
                )
            except FatalError:
                raise
            except Exception as exc:
                raise FatalError(f"could not load local Whisper model '{model_name}': {exc}") from exc
            log("local Whisper model ready; transcription is running on CPU")
        return self.whisper

    async def _local_audio_producer(self, queue: asyncio.Queue) -> None:
        """Capture continuously while the consumer transcribes earlier utterances."""
        segmenter = UtteranceSegmenter(
            silence_ms=self.args.silence_ms,
            max_seconds=self.args.local_max_utterance,
            threshold=self.args.local_vad_threshold,
        )
        try:
            async for chunk in self._audio_chunks():
                utterance = segmenter.add(chunk)
                if utterance is not None:
                    await queue.put(utterance)
            utterance = segmenter.flush()
            if utterance is not None:
                await queue.put(utterance)
            await queue.put(None)
        except Exception as exc:
            await queue.put(exc)

    async def _local_session(self) -> None:
        transcriber = await self._get_local_transcriber()
        assert self.stop_event is not None
        queue: asyncio.Queue = asyncio.Queue(maxsize=4)
        producer = asyncio.create_task(self._local_audio_producer(queue))
        stop_task = asyncio.create_task(self.stop_event.wait())
        turn_index = 0
        try:
            while not self.stop_event.is_set():
                get_task = asyncio.create_task(queue.get())
                done, _ = await asyncio.wait(
                    {get_task, stop_task}, return_when=asyncio.FIRST_COMPLETED
                )
                if stop_task in done:
                    get_task.cancel()
                    await asyncio.gather(get_task, return_exceptions=True)
                    break

                item = get_task.result()
                if item is None:
                    break
                if isinstance(item, Exception):
                    raise item

                turn_index += 1
                try:
                    text, detected_language = await asyncio.to_thread(
                        transcriber.transcribe, item, self.src
                    )
                except Exception as exc:
                    log(f"local transcription failed for one utterance: {exc}")
                    continue
                if self.args.verbose and text:
                    log(f"local transcript [lang={detected_language or '?'}]: {text}")
                if text:
                    self._on_text(text, turn_index, final=True)
        finally:
            stop_task.cancel()
            producer.cancel()
            await asyncio.gather(stop_task, producer, return_exceptions=True)

    async def _say_goodbye(self, ws) -> None:
        """Tell Fish to commit the last turn and close (best effort, <= 1.5 s)."""
        with contextlib.suppress(Exception):
            await ws.send(msgpack.packb({"type": "audio_done"}))
            deadline = time.monotonic() + 1.5
            while time.monotonic() < deadline:
                try:
                    raw = await asyncio.wait_for(
                        ws.recv(), timeout=max(0.05, deadline - time.monotonic())
                    )
                except Exception:
                    break
                if not isinstance(raw, bytes):
                    continue
                with contextlib.suppress(Exception):
                    msg = msgpack.unpackb(raw, raw=False, strict_map_key=False)
                    if msg.get("type") == "session_done":
                        break

    # -- audio capture -------------------------------------------------------

    async def _default_sink(self) -> str | None:
        try:
            res = await asyncio.to_thread(
                subprocess.run,
                ["pactl", "get-default-sink"],
                capture_output=True,
                text=True,
                timeout=3,
            )
            return res.stdout.strip() or None
        except Exception:
            return None

    async def _audio_sender(self, ws) -> None:
        try:
            async for chunk in self._audio_chunks():
                await ws.send(msgpack.packb({"type": "audio", "data": chunk}))
        except ConnectionClosed:
            pass

    async def _audio_chunks(self):
        """Yield 40 ms PCM frames from the selected output's monitor source."""
        assert self.stop_event is not None
        while not self.stop_event.is_set():
            sink = self.args.sink or await self._default_sink()
            if not sink:
                log("no default audio output found (use --sink NAME; see: pactl list short sinks)")
                if not await self._sleep_or_stop(2.0):
                    break
                continue

            # Capture the sink's monitor source. (pw-record --target=<sink>
            # links to the microphone instead of the sink monitor, and without
            # --raw it also wraps output in an AU header, so use parec.)
            source = sink if sink.endswith(".monitor") else f"{sink}.monitor"
            parec = shutil.which("parec")
            if not parec:
                raise FatalError("parec not found (install pulseaudio-utils)")

            proc = await asyncio.create_subprocess_exec(
                parec,
                f"--device={source}",
                "--format=s16le",
                f"--rate={SAMPLE_RATE}",
                "--channels=1",
                "--raw",
                "--latency-msec=60",
                "--process-time-msec=20",
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
            )
            if self.args.verbose:
                log(f"capturing audio output '{source}'")

            try:
                while not self.stop_event.is_set():
                    try:
                        chunk = await proc.stdout.readexactly(CHUNK_BYTES)
                    except asyncio.IncompleteReadError:
                        break
                    yield chunk
            finally:
                if proc.returncode is None:
                    with contextlib.suppress(ProcessLookupError):
                        proc.terminate()
                    with contextlib.suppress(Exception):
                        await asyncio.wait_for(proc.wait(), timeout=1.0)
                if (
                    not self.stop_event.is_set()
                    and proc.returncode not in (None, 0, -15, -2)
                ):
                    err = b""
                    with contextlib.suppress(Exception):
                        err = await proc.stderr.read()
                    log(
                        f"audio capture exited with code {proc.returncode}: "
                        f"{err.decode('utf-8', 'replace').strip()[:200]}"
                    )

            if self.stop_event.is_set():
                break
            log("audio capture stopped; restarting in 1s")
            if not await self._sleep_or_stop(1.0):
                break

    # -- subtitles + translation ---------------------------------------------

    def _present(self, source: str, translation: str) -> None:
        self.last_presented = (source, translation)
        if self.presenter is not None:
            self.presenter.update(source, translation)

    def _translation_source(self) -> str:
        """Source language to give the translator.

        Always 'auto' in auto mode: Google detects the language from the text
        itself. (Fish's per-line `language_code` is unreliable on short lines:
        it labels e.g. "秋田県。" as Chinese, which made translations vague.)
        """
        return self.src

    def _on_text(
        self,
        text: str,
        turn_index: int | None = None,
        final: bool = False,
    ) -> None:
        self.last_text_time = time.monotonic()
        if self.src == "auto":
            if looks_japanese(text):
                self._recent_ja = True
            elif any("a" <= ch.lower() <= "z" for ch in text) or any(
                "\uac00" <= ch <= "\ud7af" for ch in text
            ):
                self._recent_ja = False
        if turn_index is not None and turn_index != self.current_turn_index:
            # New sentence/turn: do not carry the previous sentence's English.
            self.current_turn_index = turn_index
            self.current_translation = ""
        self.pending_text = text
        self.pending_final = final
        # While a draft keeps growing in the same turn, keep showing the last
        # English line until the new translation is ready (no blank flicker).
        self._present(text, self.current_translation)
        assert self.translate_event is not None
        self.translate_event.set()

    def _is_japanese(self, text: str) -> bool:
        if self.src == "ja":
            return True
        if self.src != "auto":
            return False
        if looks_japanese(text):
            return True
        # Kanji-only line (e.g. "秋田県。") in a session that has been Japanese.
        return self._recent_ja and any("\u4e00" <= ch <= "\u9fff" for ch in text)

    def _pick_backends(self, text: str, final: bool) -> list[tuple[str, object]]:
        """Ordered translators to try for this line."""
        choice = getattr(self.args, "translator", "auto")
        if choice == "none":
            return []
        google = [("google", self.google.translate)] if self.google is not None else []
        local = (
            [("local", self.local.translate)]
            if self.local is not None and self._is_japanese(text)
            else []
        )
        if choice == "google":
            return google
        if choice == "local":
            return local
        # auto: Argos for Japanese drafts (instant, unlimited), Google for the
        # final line of each turn (better quality), with local fallback.
        if final:
            return google + local
        return (local + google) if local else google

    def _schedule_retry(self, delay: float) -> None:
        if self._retry_scheduled or self.loop is None:
            return
        self._retry_scheduled = True
        with contextlib.suppress(RuntimeError):
            self.loop.call_later(delay, self._fire_retry)

    def _fire_retry(self) -> None:
        self._retry_scheduled = False
        if self.translate_event is not None:
            self.translate_event.set()

    async def _translator_loop(self) -> None:
        assert self.translate_event is not None
        last_google_call = 0.0
        while True:
            await self.translate_event.wait()
            self.translate_event.clear()
            await asyncio.sleep(0.05)  # let a burst of drafts settle
            text = self.pending_text
            if not text:
                continue
            final = self.pending_final
            if getattr(self.args, "translator", "auto") == "none":
                self._present(text, "")
                continue
            backends = self._pick_backends(text, final)
            if not backends:
                continue

            # Only online draft translations are throttled. Local Argos is
            # fast enough to translate every draft, so English follows the
            # Japanese almost live.
            if not final and backends[0][0] == "google":
                wait = MIN_TRANSLATE_INTERVAL - (time.monotonic() - last_google_call)
                if wait > 0:
                    await asyncio.sleep(wait)
                    text = self.pending_text
                    if not text:
                        continue
                    final = self.pending_final
                    backends = self._pick_backends(text, final)
                    if not backends:
                        continue

            translation = ""
            rate_limited = False
            for name, fn in backends:
                key = (name, text)
                cached = self.translation_cache.get(key)
                if cached is not None:
                    translation = cached
                    break
                if name == "google":
                    last_google_call = time.monotonic()
                try:
                    result = await asyncio.to_thread(
                        fn, text, self._translation_source(), self.dst
                    )
                except TranslationRateLimited:
                    rate_limited = True
                    last_google_call = time.monotonic()
                    if name == "google" and len(backends) > 1:
                        log("Google Translate rate-limited; using local translator")
                    continue
                except Exception as exc:
                    log(f"translation failed via {name}: {exc}")
                    continue
                if result:
                    translation = result
                    if len(self.translation_cache) > 600:
                        self.translation_cache.clear()
                    self.translation_cache[key] = result
                    break

            if translation:
                if self.pending_text == text:
                    self.current_translation = translation
                    self._present(text, translation)
                    self.last_text_time = time.monotonic()
            elif rate_limited:
                self._schedule_retry(2.0)

    async def _clear_loop(self) -> None:
        while True:
            await asyncio.sleep(0.5)
            if self.args.clear_after <= 0:
                continue
            if (
                self.last_presented is not None
                and time.monotonic() - self.last_text_time > self.args.clear_after
            ):
                self.last_presented = None
                self.pending_text = ""
                self.pending_final = False
                self.current_translation = ""
                self.current_turn_index = None
                if self.presenter is not None:
                    self.presenter.clear()

    # -- demo mode (no API key, no audio) ------------------------------------

    async def _demo(self) -> None:
        assert self.stop_event is not None
        lines = [
            ("こんにちは、今日はいい天気ですね。", "Hello, the weather is nice today."),
            ("この映画はとても面白いです。", "This movie is very interesting."),
            (
                "字幕が画面の下に表示されていますか？長い文章もこのように折り返して表示されます。",
                "Are the subtitles showing at the bottom of the screen? Longer sentences wrap like this.",
            ),
        ]
        try:
            await asyncio.wait_for(self.stop_event.wait(), timeout=0.6)
            return
        except asyncio.TimeoutError:
            pass
        for source, translation in lines:
            if self.stop_event.is_set():
                break
            self.last_text_time = time.monotonic()
            self._present(source, translation)
            try:
                await asyncio.wait_for(self.stop_event.wait(), timeout=2.6)
            except asyncio.TimeoutError:
                pass


# --------------------------------------------------------------------------- #
# GTK4 + gtk4-layer-shell overlay
# --------------------------------------------------------------------------- #

def run_overlay(worker: Worker) -> None:
    import cairo
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Gdk", "4.0")
    gi.require_version("Gtk4LayerShell", "1.0")
    from gi.repository import Gdk, GLib, GLibUnix, Gtk, Pango, Gtk4LayerShell as LayerShell

    font_size = max(10, min(64, int(getattr(worker.args, "font_size", 18))))
    source_size = max(9, font_size - 6)
    css = """
    window.livesubs {
        background-color: transparent;
        /* Omarchy's glassy GTK css sets `window { backdrop-filter: blur(20px) }`,
           which makes Hyprland blur the whole overlay layer surface (the movie
           behind the transparent area). Turn it off for this window. */
        backdrop-filter: none;
    }
    .subtitle-box {
        background-color: rgba(0, 0, 0, 0.78);
        border-radius: 12px;
        padding: 8px 18px 10px 18px;
    }
    .original {
        color: rgba(255, 255, 255, 0.82);
        font-family: "Noto Sans CJK JP", "Noto Sans JP", "Noto Sans", sans-serif;
        font-size: __SOURCE_SIZE__px;
    }
    .translation {
        color: #ffffff;
        font-family: "Noto Sans", "Noto Sans CJK JP", "Noto Sans JP", sans-serif;
        font-size: __FONT_SIZE__px;
        font-weight: 400;
    }
    """.replace("__FONT_SIZE__", str(font_size)).replace("__SOURCE_SIZE__", str(source_size))

    class Overlay(Gtk.Application):
        def __init__(self):
            super().__init__(application_id="io.github.codesharad.livesubs", flags=0)
            self.win = None
            self.box = None
            self.src_label = None
            self.tr_label = None
            worker.presenter = self
            worker.on_finished = self._worker_finished

        def _worker_finished(self):
            GLib.idle_add(self._quit_from_idle)

        def _quit_from_idle(self):
            self.quit()
            return False

        def do_activate(self):
            win = Gtk.ApplicationWindow(application=self)
            win.add_css_class("livesubs")
            win.set_decorated(False)
            win.set_title("LiveSubs")

            LayerShell.init_for_window(win)
            LayerShell.set_namespace(win, "livesubs")
            LayerShell.set_layer(win, LayerShell.Layer.OVERLAY)
            for edge in (LayerShell.Edge.LEFT, LayerShell.Edge.RIGHT, LayerShell.Edge.BOTTOM):
                LayerShell.set_anchor(win, edge, True)
            LayerShell.set_margin(win, LayerShell.Edge.BOTTOM, 56)
            LayerShell.set_margin(win, LayerShell.Edge.LEFT, 120)
            LayerShell.set_margin(win, LayerShell.Edge.RIGHT, 120)
            LayerShell.set_keyboard_mode(win, LayerShell.KeyboardMode.NONE)

            root = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
            root.set_halign(Gtk.Align.CENTER)
            root.set_valign(Gtk.Align.END)

            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
            box.add_css_class("subtitle-box")

            src = Gtk.Label()
            src.add_css_class("original")
            src.set_wrap(True)
            src.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
            src.set_justify(Gtk.Justification.CENTER)
            src.set_max_width_chars(78)

            tr = Gtk.Label()
            tr.add_css_class("translation")
            tr.set_wrap(True)
            tr.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
            tr.set_justify(Gtk.Justification.CENTER)
            tr.set_max_width_chars(62)

            box.append(src)
            box.append(tr)
            root.append(box)
            win.set_child(root)
            win.present()

            provider = Gtk.CssProvider()
            provider.load_from_string(css)
            Gtk.StyleContext.add_provider_for_display(
                Gdk.Display.get_default(),
                provider,
                # Higher than GTK_STYLE_PROVIDER_PRIORITY_USER (800) so the
                # backdrop-filter: none override beats ~/.config/gtk-4.0/gtk.css.
                Gtk.STYLE_PROVIDER_PRIORITY_USER + 1,
            )

            box.set_visible(False)

            # Make the overlay click-through by giving its surface an empty input region.
            tries = [0]

            def make_clickthrough():
                surface = win.get_surface()
                if surface is None:
                    tries[0] += 1
                    return tries[0] < 50
                try:
                    surface.set_input_region(cairo.Region())
                except Exception as exc:
                    log(f"could not make overlay click-through: {exc}")
                return False

            GLib.idle_add(make_clickthrough)

            self.win, self.box, self.src_label, self.tr_label = win, box, src, tr
            worker.start()

        def update(self, source: str, translation: str) -> None:
            GLib.idle_add(self._apply, source, translation)

        def clear(self) -> None:
            GLib.idle_add(self._apply, "", "")

        def _apply(self, source: str, translation: str):
            if self.box is None or self.win is None:
                return False
            show_source = worker.show_source and bool(source)
            show_translation = bool(translation)
            if not show_source and not show_translation:
                self.box.set_visible(False)
                return False
            self.src_label.set_text(source or "")
            self.src_label.set_visible(show_source)
            self.tr_label.set_text(translation or "")
            self.tr_label.set_visible(show_translation)
            self.box.set_visible(True)
            return False

    app = Overlay()

    def on_signal(*_args):
        worker.stop()
        app.quit()
        return False

    GLibUnix.signal_add(GLib.PRIORITY_DEFAULT, signal.SIGINT, on_signal)
    GLibUnix.signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, on_signal)
    app.run([])


# --------------------------------------------------------------------------- #
# CLI
# --------------------------------------------------------------------------- #

def parse_args(argv: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Live multilingual subtitles for whatever is playing on Linux "
                    "(Fish Audio or local faster-whisper STT + translation + overlay).",
    )
    p.add_argument(
        "--stt", choices=("fish", "local"), default="fish",
        help="speech-to-text backend: Fish Audio streaming API or local faster-whisper "
             "(default: fish)",
    )
    p.add_argument("--key-file", help="file containing FISH_API_KEY=... (default: ~/.config/livesubs.env)")
    p.add_argument(
        "--sink",
        help="audio output (sink) to capture, e.g. from `pactl list short sinks` "
             "(default: current default output; its .monitor source is used automatically)",
    )
    p.add_argument(
        "--src", default="auto",
        help="spoken language hint like ja/zh/ko, or 'auto' to detect it (default: auto)",
    )
    p.add_argument("--dst", default="en", help="subtitle language (default: en)")
    p.add_argument("--model", default=FISH_MODEL, help=f"Fish Audio realtime model (default: {FISH_MODEL})")
    p.add_argument(
        "--local-model", default=DEFAULT_LOCAL_MODEL, metavar="NAME",
        help="faster-whisper model size, Hugging Face model ID, or local path "
             f"(default: {DEFAULT_LOCAL_MODEL}; use a multilingual model for --src auto)",
    )
    p.add_argument(
        "--local-threads", type=int, default=4, metavar="N",
        help="CPU threads for local transcription (default: 4)",
    )
    p.add_argument(
        "--local-vad-threshold", type=float, default=0.01, metavar="LEVEL",
        help="local speech energy threshold from 0 to 1; raise it if music triggers "
             "transcription (default: 0.01)",
    )
    p.add_argument(
        "--local-max-utterance", type=float, default=12.0, metavar="SECONDS",
        help="maximum local utterance length during continuous speech (default: 12)",
    )
    p.add_argument(
        "--turn-mode", choices=("vad", "auto"), default="vad",
        help="Fish only: 'vad' commits after a short pause (default, best for subtitles); "
             "'auto' uses semantic turn detection",
    )
    p.add_argument(
        "--silence-ms", type=int, default=700, metavar="MS",
        help="pause that ends a phrase in Fish VAD or local mode (default: 700)",
    )
    p.add_argument(
        "--translator", choices=("auto", "google", "local", "none"), default="auto",
        help="auto = local Argos for Japanese drafts + Google for final lines, with "
             "local fallback (default); google = Google only; local = downloaded "
             "Argos Japanese->English model only; none = transcript only",
    )
    p.add_argument(
        "--clear-after", type=float, default=6.0, metavar="SECONDS",
        help="hide subtitles after this many silent seconds (default: 6; 0 = never)",
    )
    p.add_argument(
        "--font-size", type=int, default=18, metavar="PX",
        help="subtitle font size in pixels (default: 18)",
    )
    p.add_argument(
        "--show-source", action=argparse.BooleanOptionalAction, default=False,
        help="also show the original transcript line above the translation (default: off, translation only)",
    )
    p.add_argument("--no-overlay", action="store_true", help="print subtitles to the terminal instead")
    p.add_argument("--demo", action="store_true", help="show three sample subtitles and exit (no key, no audio)")
    p.add_argument("--verbose", action="store_true", help="log committed turns and debug events")
    return p.parse_args(argv)


def _layer_shell_library() -> str | None:
    for candidate in (
        "/usr/lib/libgtk4-layer-shell.so.0",
        "/usr/lib/libgtk4-layer-shell.so",
        "/usr/lib64/libgtk4-layer-shell.so.0",
    ):
        if os.path.exists(candidate):
            return candidate
    try:
        out = subprocess.run(
            ["ldconfig", "-p"], capture_output=True, text=True, timeout=3
        ).stdout
        for line in out.splitlines():
            if "libgtk4-layer-shell.so" in line and "=>" in line:
                return line.rsplit("=>", 1)[-1].strip()
    except Exception:
        pass
    return None


def ensure_layer_shell_preload() -> None:
    """gtk4-layer-shell must be loaded before libwayland-client.

    PyGObject loads GTK (and libwayland) before the Gtk4LayerShell typelib, so
    layer surfaces silently fail unless the library is preloaded; re-exec with
    LD_PRELOAD set. The marker in LD_PRELOAD prevents an exec loop.
    """
    if "gtk4-layer-shell" in os.environ.get("LD_PRELOAD", ""):
        return
    lib = _layer_shell_library()
    if not lib:
        log("libgtk4-layer-shell not found; overlay may not appear above fullscreen windows")
        return
    env = dict(os.environ)
    env["LD_PRELOAD"] = f"{lib}:{env['LD_PRELOAD']}" if env.get("LD_PRELOAD") else lib
    os.execve(
        sys.executable,
        [sys.executable, str(Path(__file__).resolve()), *sys.argv[1:]],
        env,
    )


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    args.src = args.src.lower()

    if not args.no_overlay:
        ensure_layer_shell_preload()

    args._key = None
    if not args.demo and args.stt == "fish":
        key = load_api_key(args.key_file)
        if not key:
            print(
                "No Fish Audio API key found.\n\n"
                "Save it (readable only by you) and run again:\n"
                "    install -m 600 /dev/null ~/.config/livesubs.env\n"
                "    printf 'FISH_API_KEY=sk-fish-...\\n' > ~/.config/livesubs.env\n\n"
                "Or pass --key-file PATH, export FISH_API_KEY=... in your shell, "
                "or use --stt local for offline transcription.",
                file=sys.stderr,
            )
            return 1
        args._key = key

    if args.no_overlay:
        presenter = ConsolePresenter(args.src, args.dst, args.show_source)
        worker = Worker(args, presenter)
        if not args.demo:
            log(
                f"listening to system audio via {args.stt} STT "
                f"(src={args.src} -> dst={args.dst}). Press Ctrl+C to stop."
            )

        def on_signal(*_args):
            worker.stop()

        signal.signal(signal.SIGINT, on_signal)
        signal.signal(signal.SIGTERM, on_signal)
        return worker.run_sync()

    worker = Worker(args, None)
    run_overlay(worker)
    worker.stop()
    if worker.thread is not None:
        worker.thread.join(timeout=2.0)
    return worker.exit_code


if __name__ == "__main__":
    sys.exit(main())
