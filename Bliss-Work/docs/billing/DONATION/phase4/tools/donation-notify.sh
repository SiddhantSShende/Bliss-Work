# Sourced by donation-reconcile-run.sh and donation-watchdog.sh. PROPOSED, not installed.
# notify <level> <subject> <body>  -> journald ALWAYS; plus an HTTPS webhook when NOTIFY_URL_FILE names a non-empty file.
# The webhook URL is a secret: it is read from that file and handed to curl on stdin (--config -), never placed in argv, env or logs.
# Returns 0 when the webhook accepted it, 99 when no channel is configured, otherwise curl's exit status. The caller records the outcome.
notify() {
  local level="$1" subject="$2" body="$3" rc=0 pri="err" payload url
  [ "$level" = "recovered" ] && pri="notice"; [ "$level" = "critical" ] && pri="crit"
  if [ -n "${LOGGER_CMD:-}" ]; then printf '[%s] %s: %s\n' "$level" "$subject" "$body" | $LOGGER_CMD; else logger -t blisswork-donation -p "user.$pri" "[$level] $subject: $body" || true; fi
  if [ -n "${NOTIFY_URL_FILE:-}" ] && [ -s "$NOTIFY_URL_FILE" ]; then
    payload="$(python3 -I -c 'import json,sys;print(json.dumps({"source":"blisswork-donation-monitor","level":sys.argv[1],"subject":sys.argv[2],"body":sys.argv[3],"host":sys.argv[4]}))' "$level" "$subject" "$body" "$(hostname)")"
    url="$(head -n1 "$NOTIFY_URL_FILE")"
    printf 'url = "%s"\n' "$url" | curl -sS --fail --max-time 10 --retry 2 --retry-delay 2 -X POST -H 'Content-Type: application/json' --data "$payload" --config - -o /dev/null 2>/dev/null || rc=$?
  else rc=99; fi
  return $rc
}
heartbeat() {  # optional dead-man's switch: an external service alerts when these pings STOP (covers host down / timers dead)
  [ -n "${HEARTBEAT_URL_FILE:-}" ] && [ -s "$HEARTBEAT_URL_FILE" ] || return 0
  printf 'url = "%s"\n' "$(head -n1 "$HEARTBEAT_URL_FILE")" | curl -sS --fail --max-time 10 --retry 1 --config - -o /dev/null 2>/dev/null || return 1
}
