#!/usr/bin/env bash
# Verify canonical licence copies, Cargo package contents and release archives.
set -euo pipefail
cd "$(dirname "$0")/.."

for crate in snapcast-proto snapcast-client snapcast-server; do
    listing=$(cargo package --list --locked -p "$crate")
    for licence in LICENSE LICENSES/Apache-2.0.txt; do
        cmp "$licence" "crates/$crate/$licence"
        if ! grep -Fxq "$licence" <<< "$listing"; then
            echo "$crate package is missing $licence" >&2
            exit 1
        fi
    done
done
python3 -I scripts/test-binary-packaging.py
