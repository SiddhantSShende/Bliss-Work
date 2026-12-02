#!/usr/bin/env bash
# READ-ONLY dependency check for region-bridge. Run it on EACH host that might participate (this VM, communication.rnrtechs.com's VPS, any other
# site) and paste the output back. It never starts, stops, restarts, creates or deletes anything, never reads secrets (it prints container names,
# images, ports, volume NAMES and counts only), and does not touch Kafka or NATS data: the optional Kafka/NATS sections use metadata commands only
# and run only if you pass the matching flag.
#
#   bash region-bridge-dependency-check.sh                 # local docker/systemd/cron/listener checks
#   KAFKA_CONTAINER=task-board-prod-kafka-1 bash region-bridge-dependency-check.sh --kafka   # + consumer group / DLQ topic metadata
#   NATS_BOX=<container with the nats CLI> bash region-bridge-dependency-check.sh --nats    # + stream / consumer metadata
#
# Verdict hints at the end: any "FOUND" line means region-bridge (or NATS JetStream) is or was in use on that host; retirement must not proceed.
set +e
T="$(mktemp)"; trap 'rm -f "$T"' EXIT
say()  { printf '%s\n' "$*"; }
hit()  { printf 'FOUND: %s\n' "$*"; }
sec()  { printf '\n== %s\n' "$*"; }
D="docker"; command -v docker >/dev/null || D=""; [ -n "$D" ] && ! docker info >/dev/null 2>&1 && D="sudo -n docker"

checks() {
sec "host"; hostname; date -u +%FT%TZ; uptime -s 2>/dev/null

sec "containers (running and stopped) mentioning region-bridge or nats"
if [ -n "$D" ]; then
  $D ps -a --format '{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}' 2>/dev/null | grep -i -E 'region-bridge|region_bridge|nats' | while read -r l; do hit "container: $l"; done
  $D images --format '{{.Repository}}:{{.Tag}}\t{{.CreatedSince}}' 2>/dev/null | grep -i -E 'region-bridge|nats' | while read -r l; do say "image present: $l"; done
else say "docker not available to this user"; fi

sec "docker volumes / networks named nats or region"
if [ -n "$D" ]; then
  $D volume ls --format '{{.Name}}' 2>/dev/null | grep -i -E 'nats|region' | while read -r v; do hit "volume: $v"; done
  $D network ls --format '{{.Name}}' 2>/dev/null | grep -i -E 'nats|region|crossregion' | while read -r v; do hit "network: $v"; done
fi

sec "compose projects / files that define the cross-region overlay"
for d in /opt /srv /home /root /etc; do
  find "$d" -maxdepth 6 -not -path '*/.git/*' -not -path '*/.claude/worktrees/*' -not -path '*/node_modules/*' \( -name 'docker-compose.crossregion*.yml' -o -name 'region-*.rendered.conf' -o -name 'nats-*.conf' \) 2>/dev/null | head -20 | while read -r f; do
    case "$f" in *.rendered.conf) hit "RENDERED config (the overlay was prepared to run): $f" ;; *) say "info: $f (a repo checkout contains the opt-in overlay; this alone is not use)" ;; esac
  done
done

sec "listeners on NATS ports (client 4222, cluster 6222, gateway 7222, monitor 8222) and the bridge health port"
(ss -ltnH 2>/dev/null || netstat -ltn 2>/dev/null) | awk '{print $4}' | grep -E ':(4222|6222|7222|8222|8009)$' | while read -r l; do hit "listening: $l"; done

sec "systemd units / timers / cron mentioning region-bridge or nats"
systemctl list-units --all --no-legend 2>/dev/null | grep -i -E 'region-bridge|nats' | while read -r l; do hit "unit: $l"; done
systemctl list-timers --all --no-legend 2>/dev/null | grep -i -E 'region-bridge|nats' | while read -r l; do hit "timer: $l"; done
for f in /etc/crontab /etc/cron.d/* /var/spool/cron/crontabs/* ; do [ -r "$f" ] && grep -H -i -E 'region-bridge|nats' "$f" 2>/dev/null | while read -r l; do hit "cron: $l"; done; done

sec "firewall rules for the NATS gateway port (7222)"
(sudo -n iptables -S 2>/dev/null || iptables -S 2>/dev/null; sudo -n nft list ruleset 2>/dev/null) | grep -E '7222|nats' | while read -r l; do hit "firewall: $l"; done

sec "processes"
ps -eo pid,etimes,comm,args 2>/dev/null | awk '$3 ~ /^(region-bridge|nats-server|bridge)$/ || $4 ~ /(^|\/)(region-bridge|nats-server|bridge)$/' | while read -r l; do hit "process: $l"; done

if [ "$1" = "--kafka" ]; then
  sec "Kafka metadata (read-only: group describe and topic offsets; NO consumption)"
  K="${KAFKA_CONTAINER:?set KAFKA_CONTAINER to the kafka container name}"
  B="${KAFKA_BOOTSTRAP:-localhost:9092}"
  $D exec "$K" /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server "$B" --list 2>/dev/null | grep -i -E 'region' | while read -r g; do hit "consumer group: $g"; $D exec "$K" /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server "$B" --describe --group "$g" 2>/dev/null | head -20; done
  $D exec "$K" /opt/kafka/bin/kafka-topics.sh --bootstrap-server "$B" --list 2>/dev/null | grep -i -E 'region' | while read -r t; do say "topic: $t"; $D exec "$K" /opt/kafka/bin/kafka-get-offsets.sh --bootstrap-server "$B" --topic "$t" --time -1 2>/dev/null; $D exec "$K" /opt/kafka/bin/kafka-get-offsets.sh --bootstrap-server "$B" --topic "$t" --time -2 2>/dev/null; done
  say "(a topic whose end offset equals its start offset has never held, or no longer holds, a record)"
fi
if [ "$1" = "--nats" ]; then
  sec "NATS JetStream metadata (read-only: stream and consumer info; NO message reads)"
  N="${NATS_BOX:?set NATS_BOX to a container that has the nats CLI}"
  NU="${NATS_URL:-nats://nats:4222}"
  $D exec "$N" nats --server "$NU" stream ls -n 2>/dev/null | grep -E 'EVENTS_(IN|OUT)_' | while read -r s; do hit "stream: $s"; $D exec "$N" nats --server "$NU" stream info "$s" --json 2>/dev/null | grep -E '"messages"|"bytes"|"first_ts"|"last_ts"|"consumer_count"'; done
fi

}
checks 2>&1 | tee "$T"
found=$(grep -c '^FOUND:' "$T")

sec "summary"
if [ "$found" -gt 0 ]; then say "FOUND $found indication(s): region-bridge / NATS is or was used on this host. Do NOT retire."; else say "no indication found by these checks on this host (this is not proof for other hosts or for data kept in persistent volumes)"; fi
