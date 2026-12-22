#!/usr/bin/env python3
"""Verify the licence files included in binary release archives."""

from pathlib import Path
import runpy
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
LICENCES = ("LICENSE", "LICENSES/Apache-2.0.txt")
PACKAGE = runpy.run_path(str(ROOT / "scripts/package-release-binaries.py"))["package"]


def check_binaries(target: str, extension: str, legacy: bool = False) -> None:
    with tempfile.TemporaryDirectory() as work:
        binaries = Path(work) / "bin"
        binaries.mkdir()
        dist = Path(work) / "dist"
        expected = {}
        for name in ("snapclient-rs", "snapserver-rs"):
            payload = name.encode()
            (binaries / f"{name}{extension}").write_bytes(payload)
            expected[f"{name}-{target}{extension}"] = payload

        licence_root = ROOT
        licences = LICENCES
        if legacy:
            # The manual release workflow can also rebuild tags predating the CLA.
            licence_root = Path(work) / "legacy"
            licence_root.mkdir()
            (licence_root / "LICENSE").write_bytes((ROOT / "LICENSE").read_bytes())
            licences = ("LICENSE",)

        PACKAGE(target, binaries, dist, licence_root)
        for asset, payload in expected.items():
            if (dist / asset).read_bytes() != payload:
                raise ValueError(f"Incorrect binary asset: {asset}")
        expected.update({name: (ROOT / name).read_bytes() for name in licences})
        with tarfile.open(dist / f"snapcast-rs-{target}.tar.gz", "r:gz") as archive:
            if sorted(archive.getnames()) != sorted(expected):
                raise ValueError(f"Incorrect archive members for {target}")
            for name, payload in expected.items():
                member = archive.extractfile(name)
                if member is None or member.read() != payload:
                    raise ValueError(f"Incorrect archive member: {name}")


if __name__ == "__main__":
    check_binaries("x86_64-unknown-linux-gnu", "")
    check_binaries("x86_64-pc-windows-msvc", ".exe")
    check_binaries("x86_64-unknown-linux-gnu", "", legacy=True)
    print("Binary packages include the applicable canonical licence files.")
