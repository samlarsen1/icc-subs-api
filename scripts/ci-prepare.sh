#!/usr/bin/env bash
# Run by the shared guardrails workflow before pre-commit, so the cargo hooks have a toolchain.
set -euo pipefail
rustup show active-toolchain || rustup toolchain install
