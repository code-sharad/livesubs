"""Persistent CPU model adapter. Read length-prefixed bytes, return one JSON line."""
import json
import sys
from pathlib import Path


def whisper(name, threads, language):
    import numpy as np
    from faster_whisper import WhisperModel

    settings = dict(device="cpu", compute_type="int8", cpu_threads=int(threads))
    try:
        model = WhisperModel(name, local_files_only=True, **settings)
    except (FileNotFoundError, OSError):
        print(f"Downloading Whisper model {name}…", file=sys.stderr)
        model = WhisperModel(name, **settings)

    def transcribe(audio):
        segments, info = model.transcribe(
            np.frombuffer(audio, dtype="<i2").astype(np.float32) / 32768,
            language=None if language == "auto" else language,
            beam_size=1,
            condition_on_previous_text=False,
            vad_filter=True,
        )
        return {"text": " ".join(s.text.strip() for s in segments), "language": info.language}

    return transcribe


def argos(directory):
    import ctranslate2
    import sentencepiece

    root = Path(directory)
    tokenizer = sentencepiece.SentencePieceProcessor(model_file=str(root / "sentencepiece.model"))
    model = ctranslate2.Translator(str(root / "model"), device="cpu", compute_type="int8", intra_threads=4)

    def translate(data):
        tokens = tokenizer.encode(data.decode("utf-8"), out_type=str)
        result = model.translate_batch([tokens], beam_size=2, max_decoding_length=160)
        text = tokenizer.decode(result[0].hypotheses[0]).strip()
        return {"text": "" if set(text) <= set("⁇? ") else text}

    return translate


def main():
    infer = whisper(*sys.argv[2:]) if sys.argv[1] == "whisper" else argos(sys.argv[2])
    stream = sys.stdin.buffer
    print('{"ready": true}', flush=True)
    while size := stream.read(4):
        length = int.from_bytes(size, "little")
        data = stream.read(length)
        if len(data) != length:
            raise EOFError("Incomplete inference request")
        print(json.dumps(infer(data)), flush=True)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(json.dumps({"error": str(exc)}), flush=True)
        sys.exit(1)
