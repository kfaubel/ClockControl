#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "Usage: ./publish.sh [patch|minor|major] [--dry-run]"
}

if [[ $# -lt 1 || $# -gt 2 ]]; then
  usage
  exit 1
fi

bump="$1"
dry_run_flag=""

case "$bump" in
  patch|minor|major) ;;
  *)
    usage
    exit 1
    ;;
esac

if [[ $# -eq 2 ]]; then
  if [[ "$2" == "--dry-run" ]]; then
    dry_run_flag="-DryRun"
  else
    usage
    exit 1
  fi
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ps1_path="$script_dir/publish.ps1"

if command -v cygpath >/dev/null 2>&1; then
  ps1_path="$(cygpath -w "$ps1_path")"
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "Error: publish.sh must be run inside a git repository."
  exit 1
fi

# Block publishing when any tracked file has uncommitted changes (staged or unstaged).
if ! git diff --quiet --ignore-submodules -- || ! git diff --cached --quiet --ignore-submodules --; then
  echo "Error: tracked files have uncommitted changes. Commit or stash before publishing."
  exit 1
fi

powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$ps1_path" "$bump" $dry_run_flag
