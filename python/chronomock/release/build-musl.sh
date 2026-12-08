#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Builds the date library for musl (Alpine Linux) into <out>, with the unwinder of GCC it loads beside
# it, which release/wheel.py brings into the wheel. Runs on Alpine, from the root of the repository:
#
#     docker run --rm -v "$PWD:/src" -w /src rust:alpine sh python/chronomock/release/build-musl.sh <out>
#
# The build goes to target/musl, apart from the builds of the machine that runs the container.

set -eu
out=${1:?usage: build-musl.sh <out>}

# The wheel is tagged musllinux_1_2, and no symbol of the library says which musl it needs (musl has no
# symbol versions), so the build itself has to run on that musl series.
musl=$(ldd 2>&1 | sed -n 's/^Version //p')
case $musl in
    1.2.*) ;;
    *) echo "build-musl: this system has musl '$musl', and the wheel is tagged for the 1.2 series" >&2; exit 1 ;;
esac

# A cdylib is built without the static C runtime on musl, so it loads libgcc_s.so.1, and $ORIGIN makes it
# look for that file in its own folder, where the wheel puts it.
export RUSTFLAGS='-C target-feature=-crt-static -C link-arg=-Wl,-rpath,$ORIGIN'
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/musl}"
cargo build --release --locked -p chronomock-ffi

mkdir -p "$out"
cp "$CARGO_TARGET_DIR/release/libchronomock_ffi.so" /usr/lib/libgcc_s.so.1 "$out/"
echo "build-musl: musl $musl, $(ls "$out" | tr '\n' ' ')"
