#!/usr/bin/env bash
# Start linkscope: rebuilds first if the code changed, then opens the dashboard.
#   ./run.sh                 normal start
#   ./run.sh --no-link       any options are passed on to linkscope
set -euo pipefail
cd "$(dirname "$0")"

# Rebuild when there's no binary yet or anything in the source is newer than it.
if [[ ! -x dist/linkscope ]] || [[ -n "$(find src public Cargo.toml Cargo.lock -newer dist/linkscope 2>/dev/null | head -1)" ]]; then
  LINKSCOPE_RUN=1 ./build.sh
fi

port=8080
args=("$@")
for i in "${!args[@]}"; do [[ "${args[$i]}" == "--port" ]] && port="${args[$((i+1))]:-8080}"; done

if pgrep -x linkscope >/dev/null 2>&1; then
  echo "linkscope is already running. Opening the dashboard."
  open "http://localhost:$port"
  exit 0
fi

(sleep 1.5 && open "http://localhost:$port") &
exec ./dist/linkscope "$@"
