#!/usr/bin/env bash
# Run only on disposable GitHub-hosted Linux test runners.
set -euo pipefail
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
  sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
fi
unshare -Umr true
