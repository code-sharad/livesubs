# Contributing

Thanks for helping improve fishsubs. Bug reports, reproducible test cases,
documentation fixes, and focused pull requests are welcome.

## Development setup

Install the Linux system dependencies listed in `README.md`, then create a
virtual environment with access to the system GTK bindings:

```bash
python -m venv --system-site-packages .venv
python -m pip install -r requirements.txt -r requirements-local.txt
python -m unittest discover -s tests -v
```

`uv` users can replace the install command with:

```bash
uv pip install --python .venv/bin/python -r requirements.txt -r requirements-local.txt
```

The unit tests do not need a Fish API key, GTK display, microphone, or Whisper
model download.

## Making changes

1. Open an issue for a substantial change so the design can be discussed first.
2. Create a focused branch from `main`.
3. Keep the existing standard-library-first style and lazy imports for optional
   GUI and machine-learning dependencies.
4. Add or update tests for behavior changes.
5. Update the README when commands, language support, privacy behavior, or
   dependencies change.
6. Run the checks before submitting:

   ```bash
   python -m compileall -q fishsubs.py tests
   python -m unittest discover -s tests -v
   ./run.sh --demo --no-overlay
   git diff --check
   ```

7. Test real audio manually when changing capture, turn detection, or
   transcription. Automated tests use synthetic PCM and mocked model output.

Do not commit API keys, `.env` files, virtual environments, downloaded models,
recordings of copyrighted media, or personal audio. The `.gitignore` covers the
usual local artifacts, but please review `git diff --cached` before committing.

## Reporting bugs

Include:

- the command you ran, with secrets removed;
- your distro, Python version, audio server, and Wayland compositor;
- whether you used `--stt fish` or `--stt local`;
- the complete terminal error and `--verbose` output where safe;
- a minimal reproduction, ideally with `--no-overlay`.

Never attach private audio or an API key. Do not send copyrighted media files;
use a short recording you own or a freely licensed sample instead.
