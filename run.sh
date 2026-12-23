#!/usr/bin/env bash
# Launcher for fishsubs: runs it from the project venv.
# Stop immediately on errors, unset variables, or pipeline failures.
set -euo pipefail
cd "$(dirname "$0")"
exec .venv/bin/python fishsubs.py "$@"
