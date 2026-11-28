#!/usr/bin/env bash
# Installs the test relay (Synapse) into .relay/venv inside the project folder, from
# hash-pinned requirements. Test-only: bound to localhost, synthetic accounts, never shipped.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
if [ ! -x .relay/venv/bin/python ]; then
  if command -v uv >/dev/null; then uv venv -q --python 3.12 .relay/venv; else python3 -m venv .relay/venv; fi
fi
if command -v uv >/dev/null; then
  VIRTUAL_ENV=.relay/venv uv pip install -q --require-hashes -r tests/relay/requirements.txt
else
  .relay/venv/bin/python -m pip install -q --require-hashes -r tests/relay/requirements.txt
fi
.relay/venv/bin/python -c 'import synapse; print("test relay: synapse", synapse.__version__)'
