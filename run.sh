#!/usr/bin/env bash
# Launcher for fishsubs: runs it from the project venv.
set -euo pipefail
cd "$(dirname "$0")"
exec .venv/bin/python fishsubs.py "$@"
