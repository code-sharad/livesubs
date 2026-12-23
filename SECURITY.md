# Security policy

## Reporting a vulnerability

Please do not open a public issue for a vulnerability. Once the repository is
published on GitHub, use **Security → Report a vulnerability** to send a private
report to the maintainer.

Include the affected commit, reproduction steps, potential impact, and a
suggested fix if you have one. Do not include real API keys or private audio.

## Credential safety

Fish Audio keys are read from `FISH_API_KEY`, `--key-file`, or the legacy config
locations documented in the README. Use a key with only the required
`stt:write` scope and keep key files readable only by your user. Keys, config
files, virtual environments, and downloaded models must never be committed.

## Privacy

`--stt fish` streams system-output audio to Fish Audio. `--stt local` keeps
audio on your machine after the model has been downloaded. Translation is
independent: `--translator auto` and `--translator google` can send transcript
text to Google Translate. See the README privacy table for the available local
options.
