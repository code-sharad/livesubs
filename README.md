# LiveSubs

Live subtitles for audio playing on your computer. LiveSubs uses Rust and
[Rune](https://github.com/anomalyco/rune) for the desktop controls and
click-through overlay. It can also print captions in the terminal.

**Supported today** — Linux with PipeWire or PulseAudio. The overlay needs a
Wayland compositor with layer-shell, such as Hyprland. GNOME Wayland users can
use terminal output. Windows and macOS system capture are still to come.

## Start here

From a checkout with Rust installed, run the launcher. The first build
downloads and compiles dependencies, including the pinned Rune revision.

```bash
./run.sh
```

1. Click **Test overlay** to preview sample captions near the bottom of the
   screen (or check the **Subtitle preview** directly inside the window). This
   preview uses no audio, models or API key.
2. [Configure Fish Audio](#fish-audio) for the default low-latency streaming
   mode, or install the [local model dependencies](#local-models) for slower,
   private offline captions.
3. Play a video, choose your settings, and click **Start subtitles**.
   Click **Stop subtitles** (or **Stop preview**) to change settings or end the
   session.

The desktop starts with **Fish Audio** and **Auto → English · Google**. No
audio is sent until you start a session; Fish Audio requires an API key. For
private captions, choose **On device** and translation **Off**. Local captions
arrive after each phrase rather than as partial drafts and can lag on a CPU.
LiveSubs listens to the system output, including other applications and
notifications. It does not capture your microphone directly. **Command-line
sessions** with arguments also default to Fish Audio, but use automatic
translation; select `--translator google` for the same cloud-only path as the
desktop, or `--stt local --translator none` for private CLI captions.

## Installation

Install stable Rust with [rustup](https://rustup.rs/) and make sure Cargo is
available. The launcher also looks in the default rustup installation.
Linux builds need a C linker, OpenSSL development files and pkg-config.
Live capture uses `pactl` and `parec`. Google translation uses `curl`.

On Arch Linux with PipeWire, install any missing prerequisites with

```bash
sudo pacman -S --needed base-devel git openssl pkgconf pipewire pipewire-pulse libpulse curl python
```

Then clone and test the app.

```bash
git clone https://github.com/code-sharad/livesubs.git
cd livesubs
./run.sh --demo
```

Install fonts for the languages you want to read, for example
`noto-fonts-cjk` on Arch for Chinese, Japanese and Korean.

To add this checkout to your Linux application menu, run
`./scripts/install-desktop.sh`. It creates a per-user launcher referencing
this folder. Run the installer again if you move the project. Remove
`livesubs.desktop` from `~/.local/share/applications/` or your custom
`$XDG_DATA_HOME/applications/` to remove the shortcut.

### Local models

Rust handles capture, speech detection, streaming, translation routing and
display. Local inference runs in small, persistent Python workers so existing
faster-whisper and Argos models can be reused. Python 3.10+ is required for
those models. The demo and Fish Audio with Google or no translation run
without Python.

If you already have a working LiveSubs virtual environment, reuse it.
Otherwise run

```bash
python -m venv .venv
.venv/bin/python -m pip install -r requirements-local.txt
```

With uv, the install command is
`uv pip install --python .venv/bin/python -r requirements-local.txt`.
Set `LIVESUBS_PYTHON` to override the worker interpreter.

The first local session downloads the multilingual Whisper `small` model
from Hugging Face if it is missing. Later sessions use the cache.
Local speech detection waits for a pause (700 ms by default) or a phrase
length limit (12 seconds) before inference. It then transcribes the whole
phrase, so captions do not appear word by word. Use `--local-model base` on
slower machines and set `--src` to the spoken language to avoid automatic
language-detection overhead. Models ending in `.en` recognize English only.

Offline translation currently supports Japanese to English. Download its
optional Argos model once, then choose **Japanese → English · Offline** in the app.

```bash
.venv/bin/python scripts/install_argos_ja_en.py
```

### Fish Audio

Fish Audio provides partial drafts while speech is in progress. It requires a
key with the `stt:write` scope and may incur charges. Set `FISH_API_KEY` or
`FISH_AUDIO_API_KEY`, or add the following line to a private
`~/.config/livesubs.env` file readable only by you.

```dotenv
FISH_API_KEY=your-key-here
```

The CLI accepts `--key-file PATH` and still checks the older
`~/.config/fish-subtitles.env` and `~/.config/fish-audio.env` locations.

### Automatic English subtitles with Fish Audio

1. Select **Fish Audio** under **Transcription**.
2. Set **Translation** to **Auto → English · Google**.
3. Click **Start subtitles**. You can switch between Japanese and Hindi videos
   without changing settings.

Fish Audio receives system audio and returns text with an optional language
code. LiveSubs uses that code for each line. Google receives the transcript
for translation, including partial drafts. English captions usually pass
through unchanged. When Fish omits the language or labels mixed-script
speech as English, Google detects the language from the text. Short lines and
speech that switches languages mid-sentence can still be misidentified.
The desktop Fish session uses a 400 ms silence window to end a phrase.
This combination uses neither Whisper nor Argos. If Google is unavailable,
LiveSubs shows the original and waits a minute before retrying. The OpenCode-themed
overlay is one continuous English strip with a blurred translucent backdrop and
a thin neutral border (matched by the in-window **Subtitle preview** over a sky
background, with a 10–64 px **Subtitle size** control and expand toggle). On
Wayland compositors with background blur support such as Hyprland, the overlay
blurs only the caption strip region. It never wraps or adds an original-text
row: older words elide at the left while the newest words stay visible at the
right. Draft text is append-only: new source suffixes are translated and added
after the visible words. Alternative recognition hypotheses update pending state
without repainting or duplicating text; a committed turn can correct the visible
caption once. For Japanese and Chinese, drafts advance in short phrases
whose text agrees across successive updates. The app prefers punctuation as
a boundary and can show a stable fragment during continuous speech. Google
receives a short window of preceding text for context when translating these
drafts. LiveSubs can send the opening phrase early and display that
translation only after a later speech draft confirms the phrase.
The strip only adds the new translation. A final result or new turn
cancels an older draft request.
For other languages, drafts shorter than three words wait for more context,
and cloud translation batches four new words when possible. There is no text or layout animation.
Terminal output keeps the complete text; `--show-source` prints the original
above the translation only in terminal mode.

The equivalent terminal command uses `--src auto` for detection and
`--translator google` for cloud-only translation. The separate
`--translator auto` option can also use a local model.

```bash
./run.sh --stt fish --src auto --translator google --dst en --show-source
```

## Command line

```bash
./run.sh --demo --no-overlay                # terminal preview
./run.sh --stt local --translator none       # original-language captions
./run.sh --stt local --src ja --translator local --show-source
./run.sh --stt local --translator google --dst es
./run.sh --stt fish --translator none       # streaming originals
./run.sh --stt fish --src fr --dst en --translator google
./run.sh --help
```

Use `--no-overlay` to print captions, `--font-size 24` to set their size,
`--clear-after 3` to hide them after three seconds, or `--sink NAME` to
select an output from `pactl list short sinks`. Press Ctrl+C to stop.

For a different audio source, pipe raw 16 kHz signed 16-bit little-endian mono
PCM into `--stdin`. For example, to transcribe a local speech recording with
FFmpeg installed, run

```bash
ffmpeg -loglevel error -i speech.wav -ar 16000 -ac 1 -f s16le - | \
  ./run.sh --stdin --stt local --translator none --no-overlay
```

Run the launcher from any directory. When running a compiled binary directly,
start in the repository root so the app can find `.venv/` and
`models/ja_en/`.

## Privacy

| Setting | Where the data goes |
|---|---|
| On device / `--stt local` | Audio stays on your computer |
| Fish Audio / `--stt fish` | Audio streams to Fish Audio |
| Off / `--translator none` | No text goes to a translator |
| Japanese → English · Offline / `--translator local` | Japanese text stays local for translation |
| Auto → English · Google / `--translator google` | Text goes to Google Translate |
| `--translator auto` | Japanese drafts can use Argos. Final lines and other languages can go to Google |

Audio capture and translation are separate choices. LiveSubs does not save
recordings. Terminal output and `--verbose` logs can contain speech, so
review logs before sharing them. The Google endpoint is unofficial and can
rate-limit requests. If translation fails, LiveSubs shows the original text.

## Troubleshooting

- **No overlay** — run `./run.sh --demo --no-overlay`. If that works, check
  layer-shell support and your graphics driver.
- **Missing speech** — verify the selected output and try
  `--local-vad-threshold 0.005`. Raise it if background noise triggers lines.
  For short phrases try a language hint such as `--src fr`.
- **Model error** — check the virtual environment and first-run download.
  The local requirements pin PyAV below 19 for faster-whisper compatibility.
- **Fish Audio rejects the connection** — check the API key, scope and balance.
- **Previous version** — `./run.sh --legacy --demo` runs the original Python
  app. It still needs the dependencies in `requirements.txt` and, for its
  overlay, system GTK4, PyGObject, cairo and gtk4-layer-shell. Create its
  virtual environment with `--system-site-packages` to use system bindings.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and testing, and
[SECURITY.md](SECURITY.md) for reporting security issues.

## Landing page

The project site is a static page in [`docs/`](docs/index.html), using the
same Inter and IBM Plex Mono fonts as the desktop controls. Preview it from
the repository root with:

```bash
python3 -m http.server 8000 --directory docs
```

Then open `http://localhost:8000`.

### Deploy to Vercel

[![Deploy with Vercel](https://vercel.com/button)](https://vercel.com/new/clone?repository-url=https://github.com/code-sharad/livesubs)

The repository includes `vercel.json` and `.vercelignore`, so Vercel serves
the `docs/` folder directly with no build step and leaves the Rust and Python
files out of the deployment. Import the repository at
[vercel.com/new](https://vercel.com/new) and keep the default settings, or
deploy from the repository root with the Vercel CLI:

```bash
npx vercel@latest --prod
```

GitHub Pages can also serve the `main` branch `/docs` folder.

## License

[MIT](LICENSE) © 2026 Sharad Bhadait. Model weights and third-party services
have their own licenses and terms.
