# LiveSubs

Live multilingual subtitles for anything playing on Linux.

LiveSubs captures a PipeWire/PulseAudio output, transcribes speech with **Fish
Audio's streaming API** or **local faster-whisper**, optionally translates the
text, and displays it in a click-through GTK4 overlay. A terminal-only mode is
also available.

## Features

- **Two speech-to-text backends**
  - `fish`: low-latency streaming drafts and committed turns.
  - `local`: offline faster-whisper transcription on CPU after the one-time
    model download; no Fish API key required.
- **Multilingual transcription**: auto-detect the spoken language with
  `--src auto`, or pin a language such as `ja`, `fr`, `ko`, `zh`, or `es`.
- **Flexible translation**: local Japanese→English, Google Translate, or the
  original transcript without translation.
- **Linux desktop overlay**: transparent, click-through GTK4 layer-shell
  subtitles for Wayland compositors such as Hyprland.
- **Terminal output** for debugging, scripting, and non-Wayland sessions.
- **No media downloads or audio recordings**: audio is processed as a live
  stream. See [Privacy](#privacy) for the cloud options.

## How it works

```text
PipeWire/PulseAudio output
        │ parec: 16 kHz, mono PCM
        ▼
┌───────────────────┐
│ Speech-to-text    │  Fish Audio streaming API
│ (--stt)           │  or local faster-whisper
└───────────────────┘
        │ transcript
        ▼
┌───────────────────┐
│ Translation       │  local Argos, Google, auto, or none
│ (--translator)    │
└───────────────────┘
        │
        ▼
GTK4 layer-shell overlay or terminal
```

Fish produces partial drafts and final turns. Local mode buffers an utterance
until a pause (700 ms by default) and then transcribes it, so it does **not**
produce partial drafts. Continuous speech is committed at least every 12
seconds by default.

## Requirements

- Linux with PipeWire + `pipewire-pulse`, or PulseAudio
- `parec` and `pactl` (`libpulse`; often packaged as `pulseaudio-utils`)
- Python 3.10 or newer
- For the overlay: GTK4, PyGObject, cairo, and `gtk4-layer-shell`
- For local STT: enough disk space for the selected Whisper model and a CPU
  capable of running CTranslate2

On Arch Linux, the desktop dependencies can be installed with:

```bash
sudo pacman -S pipewire pipewire-pulse libpulse gtk4 python-gobject python-cairo gtk4-layer-shell
```

The terminal-only mode does not import GTK.

## Installation

Clone the project and create a virtual environment with access to the system
GTK bindings:

```bash
git clone https://github.com/code-sharad/livesubs.git
cd livesubs
python -m venv --system-site-packages .venv
```

Install the base dependencies with either `uv`:

```bash
uv pip install --python .venv/bin/python -r requirements.txt
```

or pip:

```bash
.venv/bin/python -m pip install -r requirements.txt
```

For local speech-to-text, also install the local dependencies:

```bash
uv pip install --python .venv/bin/python -r requirements-local.txt
# Or: .venv/bin/python -m pip install -r requirements-local.txt
```

`requirements-local.txt` currently constrains PyAV to `<19` because
faster-whisper 1.2.1 is incompatible with an argument removed in PyAV 19.

### Optional offline Japanese→English translation

Download the Argos model into the ignored `models/` directory:

```bash
.venv/bin/python scripts/install_argos_ja_en.py
```

The project code is MIT-licensed. Separately downloaded model weights and
third-party services have their own licenses and terms.

## Quick start

Play audio in Firefox, a video player, or another application, then run:

```bash
./run.sh --demo                 # three sample subtitles; no key or audio needed
./run.sh --stt local            # local multilingual STT, auto-detected language
./run.sh --stt local --src ja   # local STT with a Japanese language hint
./run.sh --stt local --src fr   # local STT with a French language hint
```

The first local run downloads `--local-model` from the Hugging Face Hub. The
default is the multilingual `small` model. Later runs use the cached model.
Models ending in `.en` are English-only; do not use one for multilingual mode.

To use Fish Audio instead, save an API key with the `stt:write` scope:

```bash
install -m 600 /dev/null ~/.config/livesubs.env
printf 'FISH_API_KEY=sk-fish-...\n' > ~/.config/livesubs.env
./run.sh --stt fish
```

`FISH_API_KEY`, `FISH_AUDIO_API_KEY`, and `--key-file PATH` are also supported.
The legacy `~/.config/fish-subtitles.env` and `~/.config/fish-audio.env` files
remain supported after the LiveSubs rename. Fish remains the default backend
for backward compatibility. Check Fish
Audio's current pricing and key requirements before using the cloud backend.

## Common configurations

### Multilingual local transcription with translated English subtitles

```bash
./run.sh --stt local --src auto --dst en --translator auto
```

This transcribes audio locally. Transcript text is still sent to Google for
non-Japanese translation and final-line refinement; this is **not fully
offline**.

### Offline original-language subtitles

```bash
./run.sh --stt local --src auto --translator none --show-source
```

After the Whisper model download, this keeps both audio and transcript text on
your machine. It displays the original transcript without translating it.

### Fully offline Japanese→English subtitles

First install the optional Argos model, then run:

```bash
./run.sh --stt local --src ja --dst en --translator local
```

Offline translation currently supports Japanese→English only. Local
**transcription** is multilingual; local **translation** is a separate,
currently narrower feature.

### Terminal output and useful controls

```bash
./run.sh --no-overlay               # print subtitles in the terminal
./run.sh --show-source              # show original text above the translation
./run.sh --src auto                 # detect the spoken language (default)
./run.sh --dst es                   # translate subtitles into Spanish
./run.sh --font-size 20             # overlay font size in px
./run.sh --clear-after 3            # hide subtitles after 3 silent seconds
./run.sh --sink NAME                # capture a specific output
./run.sh --verbose                  # transcript and connection diagnostics
```

List available audio outputs with `pactl list short sinks`. By default,
LiveSubs captures everything playing on the current default output, including
other applications and notification sounds.

### Local performance and turn detection

```bash
./run.sh --stt local --local-model base     # smaller/faster, usually less accurate
./run.sh --stt local --local-model small    # default quality/speed balance
./run.sh --stt local --local-threads 8      # tune for your CPU
./run.sh --stt local --silence-ms 900       # wait for a longer pause
./run.sh --stt local --local-max-utterance 8
./run.sh --stt local --local-vad-threshold 0.02
```

Local transcription latency is the pause timeout plus model inference time.
Larger models can improve accuracy but increase latency and memory use. If
background music or system sounds trigger transcription, raise
`--local-vad-threshold`. For short utterances in a known language, `--src`
can be more reliable than automatic language detection.

Fish-specific options include `--model`, `--turn-mode vad|auto`, and
`--key-file`. Run `./run.sh --help` for the complete CLI.

## Privacy

Speech-to-text and translation are independent network boundaries:

| Configuration | Audio | Transcript text |
|---|---|---|
| `--stt fish` | Streamed to Fish Audio | Depends on `--translator` |
| `--stt local` | Stays local after model download | Depends on `--translator` |
| `--translator auto` | No change to STT behavior | Japanese drafts can use local Argos; final lines and other languages can go to Google |
| `--translator google` | No change to STT behavior | Sent to Google Translate |
| `--translator local` | No change to STT behavior | Local Japanese→English only |
| `--translator none` | No change to STT behavior | Not sent to a translator |

Nothing is recorded to disk by the application and the source media is never
downloaded. Whisper models are cached by the Hugging Face Hub; the Argos model
is stored in `models/ja_en/`. The Google integration uses unofficial,
rate-limited web endpoints and may change or become unavailable.

## Troubleshooting

Run with `--no-overlay --verbose` to separate transcription problems from GUI
problems.

- **Fish 401/403**: check the key and its `stt:write` scope.
- **Fish 402**: check the account balance or key spend limit.
- **No local transcription**: try `--local-vad-threshold 0.005`, check the
  selected sink, and watch `--verbose` output.
- **Music causes false transcription**: raise `--local-vad-threshold`.
- **Wrong detected language on short lines**: set `--src` explicitly.
- **Overlay missing on Hyprland**: install `gtk4-layer-shell` and check the
  terminal logs. The launcher preloads the layer-shell library before GTK.
- **No audio device**: run `pactl get-default-sink` and `pactl list short sinks`.

## Development

```bash
.venv/bin/python -m compileall -q livesubs.py scripts tests
.venv/bin/python -m unittest discover -s tests -v
./run.sh --demo --no-overlay
git diff --check
```

The unit tests use synthetic PCM and mocked model output; they do not download
models or require a Fish key. Real-audio behavior should also be tested when
changing audio capture, segmentation, or model integration.

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md),
[SECURITY.md](SECURITY.md), and the GitHub issue templates.

## License

[MIT](LICENSE) © 2026 Sharad Bhadait
