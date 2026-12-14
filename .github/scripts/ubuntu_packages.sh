#!/usr/bin/env bash
# The CI tools come from Ubuntu. A runner can also have unrelated package
# repositories whose outages would otherwise stop apt before tests start.
set -euo pipefail
sources=/etc/apt/sources.list.d/ubuntu.sources
if [ ! -s "$sources" ]; then sources=/etc/apt/sources.list; fi
apt=(sudo apt-get -o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=-)
"${apt[@]}" update
"${apt[@]}" install -y --no-install-recommends "$@"
