#!/usr/bin/env python3
"""Download the optional Argos Japanese-to-English translation model."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import tempfile
import urllib.request
import zipfile
from pathlib import Path

INDEX_URL = "https://raw.githubusercontent.com/argosopentech/argospm-index/main/index.json"
REQUIRED_FILES = (
    "metadata.json",
    "sentencepiece.model",
    "model/model.bin",
    "model/shared_vocabulary.txt",
)


def fetch(url: str, destination: Path, timeout: int = 120) -> None:
    request = urllib.request.Request(url, headers={"User-Agent": "fishsubs-model-installer/1"})
    with urllib.request.urlopen(request, timeout=timeout) as response, destination.open("wb") as output:
        shutil.copyfileobj(response, output)


def version_key(package: dict) -> tuple[int, ...]:
    return tuple(int(part) for part in package["package_version"].split("."))


def https_link(package: dict) -> str | None:
    for link in package.get("links") or []:
        if isinstance(link, str) and link.startswith("https://"):
            return link
    return None


def install(destination: Path) -> None:
    if all((destination / name).is_file() for name in REQUIRED_FILES):
        print(f"Japanese-to-English model is already installed in {destination}")
        return

    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="fishsubs-model-") as temp_name:
        temp = Path(temp_name)
        index_path = temp / "index.json"
        archive_path = temp / "model.argosmodel"

        print("Finding the Japanese-to-English Argos package...")
        fetch(INDEX_URL, index_path, timeout=30)
        packages = json.loads(index_path.read_text(encoding="utf-8"))
        candidates = [
            package
            for package in packages
            if package.get("from_code") == "ja"
            and package.get("to_code") == "en"
            and https_link(package) is not None
        ]
        if not candidates:
            raise RuntimeError("no Japanese-to-English HTTPS package found in the Argos index")
        package = max(candidates, key=version_key)
        url = https_link(package)
        assert url is not None

        print(f"Downloading Argos model {package['package_version']} (approximately 128 MB)...")
        fetch(url, archive_path)
        staged = temp / "ja_en"
        with zipfile.ZipFile(archive_path) as archive:
            names = [name for name in archive.namelist() if not name.endswith("/")]
            for relative in REQUIRED_FILES:
                matches = [
                    name
                    for name in names
                    if name == relative or name.endswith("/" + relative)
                ]
                if len(matches) != 1:
                    raise RuntimeError(f"expected one {relative} in the model archive")
                target = staged / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(matches[0]) as source, target.open("wb") as output:
                    shutil.copyfileobj(source, output)

        if destination.exists():
            raise RuntimeError(f"incomplete model directory exists: {destination}; remove it and retry")
        shutil.move(str(staged), str(destination))
        print(f"Installed Japanese-to-English model in {destination}")


def main() -> int:
    project_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dest",
        type=Path,
        default=project_root / "models" / "ja_en",
        help="installation directory (default: models/ja_en)",
    )
    args = parser.parse_args()
    install(args.dest.expanduser().resolve())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
