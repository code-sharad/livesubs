# fishsubs — live subtitles for anything playing on Linux

Watches the audio Firefox (or any app) is playing, transcribes the speech with
Fish Audio's realtime speech-to-text (`transcribe-stream-2`, language
auto-detected), translates it to English (or `--dst`) and shows it as a
click-through overlay at the bottom of the screen.

```
PipeWire output (Firefox) ──pw-record──► Fish Audio /v1/asr/realtime (transcribe-stream-2)
       ──drafts / committed──► Google translate (auto → en)
       ──► GTK4 + gtk4-layer-shell overlay (Hyprland / Wayland)
```

Nothing is recorded to disk and the movie is never downloaded. Only audio chunks
are streamed to Fish Audio; subtitle text is sent to the Google Translate endpoint.

## Setup

Already prepared in this folder (`.venv` with `websockets` and `msgpack`, using the
system PyGObject/GTK4 for the overlay).

Save your Fish Audio API key once (readable only by you):

```bash
install -m 600 /dev/null ~/.config/fish-subtitles.env
printf 'FISH_API_KEY=sk-fish-...\n' > ~/.config/fish-subtitles.env
```

The key needs the **`stt:write`** scope (or be a Classic key) and some API credit.
`--key-file PATH` and the `FISH_API_KEY` environment variable also work.

## Use

Play the movie in Firefox, then in a terminal:

```bash
cd ~/Work/fish-subtitles
./run.sh
```

The overlay appears at the bottom center when someone speaks and disappears after
6 seconds of silence. It is click-through and works above fullscreen windows on
Hyprland (GTK4 layer-shell). Press **Ctrl+C** in the terminal to stop.

Useful variants:

```bash
./run.sh --demo               # show three sample subtitles, no key / no audio needed
./run.sh --no-overlay         # print subtitles in the terminal (debug / no GUI)
./run.sh --src ja             # hint the spoken language (default: auto-detect)
./run.sh --dst es             # translate into another language (default: en)
./run.sh --font-size 16       # subtitle font size in px (default: 18)
./run.sh --show-source        # also show the original transcript (default: English only)
./run.sh --turn-mode auto     # semantic turn detection instead of 700 ms silence
./run.sh --silence-ms 900     # pause that ends a phrase in vad mode (default: 700)
./run.sh --clear-after 3      # hide subtitles sooner after silence (0 = never)
./run.sh --sink NAME          # capture a specific output (pactl list short sinks)
./run.sh --verbose            # log committed turns, detected language and debug events
./run.sh --translator auto    # default: local drafts + Google final lines
./run.sh --translator local   # offline only (bundled Argos Japanese->English)
./run.sh --translator google  # Google only
./run.sh --translator none    # original transcript only, no translation
```

The spoken language is detected automatically (no `language_hints` are sent to
Fish Audio). Fish's per-line `language_code` is unreliable on short lines (it
labels `秋田県。` as Chinese), so translation always asks the translator to detect
the language from the text; use `--src ja` to lock it if you prefer.

**Translation (default `--translator auto`)**

- Japanese drafts are translated locally with an Argos Japanese→English
  CTranslate2 model (`models/ja_en/`, ~128 MB). It runs on CPU in ~20 ms per
  line, so English follows the Japanese drafts almost live and never hits a
  rate limit.
- The final (committed) line of each turn is translated again by Google
  Translate for better quality. Google's free hosts are rotated
  (`clients5.google.com`, `translate.googleapis.com`, `translate.google.com`)
  and each host backs off for 60 s on HTTP 429. If all hosts are unavailable,
  the local translation is kept.
- Non-Japanese audio (auto-detected from the transcript) uses Google.
- `--translator local` stays fully offline for Japanese→English.

**Turn detection** is `vad` by default: a phrase commits after ~700 ms of
silence, so final lines arrive promptly. `--turn-mode auto --silence-ms 900`
switches to Fish's semantic turn detection or a different pause length.
`--silence-ms 900` alone changes the pause in vad mode.

Audio is captured from the **default output** (everything playing there). Keep
other audio quiet while watching; or pick a different sink with `--sink`.

## Requirements (Arch)

- `pipewire` + `pipewire-pulse` (or PulseAudio)
- `parec` (`pulseaudio-utils` / `libpulse` tools) — captures the monitor source
- `pactl` (libpulse)
- `gtk4`, `python-gobject`, `python-cairo`, `gtk4-layer-shell`
- Python venv dependencies: `websockets`, `msgpack`, `ctranslate2`, `sentencepiece`
- Local Japanese→English model in `models/ja_en/` (Argos `translate-ja_en-1_1.argosmodel`, extracted)
  — only `sentencepiece.model`, `model/model.bin`, and `metadata.json` are used

## Notes / limitations

- Fish Audio `transcribe-stream-2` pricing: $0.12/session hour through Dec 31, 2026,
  then $0.26/session hour. The local Argos model is free; Google Translate is the
  free web endpoint (no key).
- System audio is read from the selected sink's `.monitor` source with `parec`
  (16 kHz mono, low latency). Pitch/format conversion is done by PipeWire, so the
  audio sent to Fish is real system output, not the microphone.
- Draft English comes from local Argos within ~0.05 s of each Fish draft; the
  final line gets Google's better translation about 0.3–1 s after the phrase
  ends. Phrase finalisation itself comes ~0.7 s after the speaker pauses.
- On startup, the script re-executes itself with `LD_PRELOAD=libgtk4-layer-shell.so.0`.
  That is needed on Arch so the layer surface is created instead of a plain window.
- If nothing shows up, check `./run.sh --no-overlay --verbose`: 401 = bad key,
  402 = no balance, 403 = key lacks `stt:write` scope.
