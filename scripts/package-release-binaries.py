#!/usr/bin/env python3
"""Package the two release binaries and their licence texts for one target."""

import argparse
from pathlib import Path
import shutil
import tarfile


def package(target: str, binaries: Path, dist: Path, licence_root: Path) -> None:
    extension = ".exe" if "windows" in target.split("-") else ""
    dist.mkdir(parents=True, exist_ok=True)

    assets = []
    for name in ("snapclient-rs", "snapserver-rs"):
        dest = dist / f"{name}-{target}{extension}"
        shutil.copy2(binaries / f"{name}{extension}", dest)
        assets.append(dest)

    with tarfile.open(dist / f"snapcast-rs-{target}.tar.gz", "w:gz") as archive:
        for asset in assets:
            archive.add(asset, arcname=asset.name)
        archive.add(licence_root / "LICENSE", arcname="LICENSE")
        apache = licence_root / "LICENSES/Apache-2.0.txt"
        if apache.exists():
            archive.add(apache, arcname="LICENSES/Apache-2.0.txt")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target")
    parser.add_argument("binaries", type=Path)
    parser.add_argument("dist", type=Path)
    parser.add_argument("--licence-root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    package(args.target, args.binaries, args.dist, args.licence_root)
