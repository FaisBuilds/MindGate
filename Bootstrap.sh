#!/bin/bash
#
# MindGate bootstrap — thin entry point kept at the repo root so the
# landing page's curl command and the in-repo copy stay consistent.
# The real bootstrap lives at installer/Bootstrap.sh (single source of
# truth — these two were duplicated once and drifted apart).
set -euo pipefail

exec "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/installer/Bootstrap.sh" "$@"