# Contributing

Thanks for helping improve LiveSubs. Bug reports, reproducible test cases,
documentation fixes, and focused pull requests are welcome.

## Development setup

Install the Linux dependencies from [README.md](README.md) and stable Rust.
Run the following from the repository root.

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --no-default-features --locked
./run.sh --demo --no-overlay
git diff --check
```

The Rust tests exercise PCM segmentation, the streaming protocol over an
in-memory socket, caption formatting and Rune controls. They need no display,
key or model. The desktop feature is enabled by default. For a terminal-only
build use `cargo build --locked --no-default-features` and pass `--no-overlay`.

To check the live Google endpoint, run
`cargo test --locked multilingual_cloud_captions -- --ignored`. This sends
fixed sample sentences to Google. It uses no audio or Fish API key.

## Code layout

- `src/audio.rs` owns Linux output capture, raw PCM input and turn detection.
- `src/local.rs` manages the Python model processes in `src/inference.py`.
- `src/fish.rs` handles realtime transcription and `src/translate.rs` selects
  translation providers.
- `src/session.rs` coordinates the pipeline, cancellation and caption expiry.
- `src/desktop.rs` owns the Rune control window and Wayland overlay.
  `src/desktop/panel.rs` draws the controls with the OpenCode theme.

## Making changes

1. Add tests for behavior changes and update the README when commands,
   language support, privacy or dependencies change.
2. Test the desktop with `./run.sh --demo`. Verify the caption stays on one
   line, clicks pass through to the window underneath, and the overlay exits.
3. For capture and speech changes, test an isolated output or a speech sample
   you have permission to use. See the raw PCM example in the README.
4. If changing the original app, install both Python requirements files and
   run `.venv/bin/python -m unittest discover -s tests -v`.

Do not commit API keys, `.env` files, virtual environments, downloaded models,
recordings of copyrighted media, or personal audio. The `.gitignore` covers the
usual local artifacts, but please review `git diff --cached` before committing.

## Reporting bugs

Include:

- the command you ran, with secrets removed;
- your distro, Rust version, audio server, Wayland compositor and Python version if relevant;
- whether you used `--stt fish` or `--stt local`;
- the complete terminal error and `--verbose` output where safe;
- a minimal reproduction, ideally with `--no-overlay`.

Never attach private audio or an API key. Do not send copyrighted media files;
use a short recording you own or a freely licensed sample instead.
