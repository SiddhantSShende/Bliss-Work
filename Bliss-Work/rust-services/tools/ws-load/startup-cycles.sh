#!/usr/bin/env bash
# Repeated ws-gateway stop/start cycles in the ISOLATED ws-load-test project; records
# time-to-healthz / readyz / authenticated handshake, exit code and restart count.
# usage: startup-cycles.sh CYCLES [graceful|kill] tokens.jsonl
set -u
N=${1:-5}; MODE=${2:-graceful}; TOK=${3:?tokens.jsonl}
HERE=$(cd "$(dirname "$0")" && pwd)
C=ws-load-test-ws-gateway-1; PORT=${WS_GATEWAY_PORT:-8090}
[[ $(docker inspect -f '{{index .Config.Labels "com.docker.compose.project"}}' $C) == ws-load-test ]] || { echo "refusing: not the ws-load-test project"; exit 3; }
now() { date +%s.%N; }
for i in $(seq 1 "$N"); do
  if [[ $MODE == kill ]]; then docker kill -s KILL $C >/dev/null; else docker stop -t 30 $C >/dev/null; fi
  ec=$(docker inspect -f '{{.State.ExitCode}}' $C)
  t0=$(now); docker start $C >/dev/null
  th=; tr=; tw=
  for _ in $(seq 1 600); do
    [[ -z $th ]] && curl -sf -o /dev/null http://127.0.0.1:$PORT/healthz && th=$(now)
    [[ -z $tr ]] && curl -sf -o /dev/null http://127.0.0.1:$PORT/readyz && tr=$(now)
    if [[ -n $tr && -z $tw ]]; then python3 "$HERE/handshake-check.py" 127.0.0.1 $PORT "$TOK" 2>&1 | head -1 | grep -q '^PASS' && tw=$(now); fi
    [[ -n $tw ]] && break; sleep 0.1
  done
  printf 'cycle=%d mode=%s prev_exit=%s healthz=%.2fs readyz=%.2fs ws_ok=%.2fs restarts=%s oom=%s\n' "$i" "$MODE" "$ec" \
    "$(echo "${th:-0}-$t0"|bc)" "$(echo "${tr:-0}-$t0"|bc)" "$(echo "${tw:-0}-$t0"|bc)" \
    "$(docker inspect -f '{{.RestartCount}}' $C)" "$(docker inspect -f '{{.State.OOMKilled}}' $C)"
done
