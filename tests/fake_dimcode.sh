#!/bin/sh
test "$HOME" -ef . && test -s .dimcode/v2/providers.json || exit 1
printf '%s\n' "$@" > args
