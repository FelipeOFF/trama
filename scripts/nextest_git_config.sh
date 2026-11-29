#!/bin/sh
# Nextest setup script: every test process runs git without the global and system gitconfig of
# whoever runs the suite, so a signing setup there (commit.gpgsign, an SSH signer) never reaches
# the commits the tests make.
set -eu
printf 'GIT_CONFIG_GLOBAL=/dev/null\nGIT_CONFIG_NOSYSTEM=1\n' >> "$NEXTEST_ENV"
