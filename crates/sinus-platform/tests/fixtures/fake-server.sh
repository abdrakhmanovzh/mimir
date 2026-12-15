#!/bin/sh
SINUS_FAKE_SERVER_BIND="$2" SINUS_FAKE_SERVER_DATA_DIR="$4" \
    exec "$(cat "$4/test-binary")" --exact server::fake_server_process --ignored --nocapture
