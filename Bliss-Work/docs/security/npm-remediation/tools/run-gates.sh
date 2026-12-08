#!/usr/bin/env bash
# usage: run-gates.sh <label>   (runs in verify tree, sequentially, niced)
L=$1; cd /home/blisswork/npm-remediation-verify/Bliss-Work || exit 1
O=/home/blisswork/npm-remediation-verify/logs/$L; mkdir -p $O
run(){ n=$1; shift; s=$(date +%s); nice -n 10 "$@" > $O/$n.log 2>&1; rc=$?; echo "$n exit=$rc secs=$(( $(date +%s)-s ))" | tee -a $O/summary.txt; }
: > $O/summary.txt
run typecheck npm run typecheck
run lint npm run lint
run test-shared npm test -w @taskboard/shared
run test-ui npm test -w @taskboard/ui
run test-app npm test -w @taskboard/app
run test-mobile npm test -w @taskboard/mobile
run test-graph-gw npm test -w @taskboard/graph-gw
run test-desktop-vitest bash -c 'cd apps/desktop && npx vitest run --passWithNoTests'
export VITE_AUTH_BASE=/api/auth VITE_TASK_BASE=/api/tasks VITE_NOTIFICATION_BASE=/api/notifications VITE_MESSAGING_BASE=/api/messaging VITE_INTEGRATIONS_BASE=/api/integrations VITE_TELEMETRY_BASE=/api/telemetry VITE_STICKY_BASE=/api/sticky VITE_WS_URL=/ws
run build-web npm run build -w @taskboard/web
run build-desktop npm run build -w @taskboard/desktop
run check-migrations npm run check:migrations
run check-i18n npm run i18n:check
run check-office-readers npm run check:office-readers
echo DONE >> $O/summary.txt
