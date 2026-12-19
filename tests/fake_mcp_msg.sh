#!/bin/sh
# The Rust tests execute this file directly. Creating scripts during a parallel
# test run can leave a forked child holding a writable descriptor at exec time.
set -eu
text=$(cat)
case "$text" in
  "hello world")
    if [ "$#" != 5 ] || [ "$1" != "msg" ] || [ "$2" != "--as" ] ||
        [ "$3" != "a0123456789b" ] || [ "$4" != "peer" ] ||
        [ "$5" != "--stdin" ] || [ "$BACKMUX_ID" != "$3" ]; then
      echo "bad args: $*" >&2
      exit 2
    fi
    printf 'a1b2c3\n'
    ;;
  later)
    printf 'd4e5f6\n'
    printf 'backmux: queued for peer (position 3)\n' >&2
    ;;
  overflow)
    printf 'backmux: peer: message queue full (64 messages)\n' >&2
    exit 1
    ;;
  hi)
    echo abc123
    sleep 45 &
    exec sleep 100
    ;;
  *) exit 2 ;;
esac
