#!/bin/sh
MIMIR_TEST_SERVER_BIND="$2" MIMIR_TEST_SERVER_CONFIG="$6" MIMIR_TEST_SERVER_DATA="$4" \
    exec "$(cat "$4/test-binary")" --exact ai::managed_server_process --ignored --nocapture
