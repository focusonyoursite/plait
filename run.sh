#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

MODE="${1:-}"
case "$MODE" in
  --mcp)
    shift
    cargo build --release --bin plait-mcp >/dev/null
    exec "$ROOT/target/release/plait-mcp" "$@"
    ;;
  --server)
    shift
    cargo build --release --bin plait-server >/dev/null
    exec "$ROOT/target/release/plait-server" "$@"
    ;;
  *)
    cargo build --release --bin plait >/dev/null
    exec "$ROOT/target/release/plait" "$@"
    ;;
esac
