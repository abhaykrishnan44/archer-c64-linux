#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Host side: run a command in the build container with the agreed limits.
R=$(cd "$(dirname "$0")/../.." && pwd)
exec docker run --rm --cpus 3 --memory 1800m -u "$(id -u):$(id -g)" -e EXTRA -e DIAG -e TEST -e CONFIG_ONLY -e J -e K -e KERNEL \
  -v "$R:/w" "${A8_IMAGE:-a8-build}" nice -n 15 "$@"
