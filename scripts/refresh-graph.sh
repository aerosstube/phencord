#!/bin/sh
# Rebuilds the local Graphify AST + Cargo knowledge graph (zero LLM API cost).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if ! command -v graphify >/dev/null 2>&1; then
  echo "graphify CLI not found in PATH" >&2
  exit 1
fi

graphify extract . --code-only --cargo --force
graphify cluster-only . --no-label
graphify tree --label Phencord
echo "Updated graphify-out/ (graph.json, GRAPH_REPORT.md, graph.html, GRAPH_TREE.html)"
