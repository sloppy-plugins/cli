#!/bin/sh
set -eu

# Swift Build's Command Line Tools integration adds nonexistent Xcode search
# paths. Use the complete developer installation without changing xcode-select.
if [ -z "${DEVELOPER_DIR:-}" ]; then
    developer_directory=$(xcode-select -p)
    case "$developer_directory" in
        */CommandLineTools)
            if [ ! -d /Applications/Xcode.app/Contents/Developer ]; then
                echo 'Native builds require Xcode. Install it or set DEVELOPER_DIR to its Developer directory.' >&2
                exit 1
            fi
            DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
            export DEVELOPER_DIR
            ;;
    esac
fi

compiler=$1
shift
exec xcrun "$compiler" "$@"
