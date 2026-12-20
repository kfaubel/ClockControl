#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "Usage: ./build-release.sh [output-path]"
}

if [[ $# -gt 1 ]]; then
  usage
  exit 1
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ps1_path="$script_dir/build-release.ps1"

if command -v cygpath >/dev/null 2>&1; then
  ps1_path="$(cygpath -w "$ps1_path")"
fi

if [[ $# -eq 1 ]]; then
  output_path="$1"
  if command -v cygpath >/dev/null 2>&1; then
    output_path="$(cygpath -w "$output_path")"
  fi
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$ps1_path" -Output "$output_path"
else
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$ps1_path"
fi
