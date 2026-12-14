#!/bin/sh
set -eu

toolchain=$1
shift
if ! rustup run "$toolchain" rustc --version >/dev/null; then
    printf 'Rust toolchain "%s" is unavailable. Install it with:\n  rustup toolchain install %s --profile minimal --component clippy --component rustfmt\n' "$toolchain" "$toolchain" >&2
    exit 1
fi
# Select every Rust executable explicitly, including Cargo subcommands. A
# system rustc earlier in PATH must not supply an incompatible standard library.
RUSTC=$(rustup which --toolchain "$toolchain" rustc)
RUSTDOC=$(rustup which --toolchain "$toolchain" rustdoc)
export RUSTC RUSTDOC
PATH="$(dirname "$RUSTC"):$PATH"
export PATH
exec "$(rustup which --toolchain "$toolchain" cargo)" "$@"
