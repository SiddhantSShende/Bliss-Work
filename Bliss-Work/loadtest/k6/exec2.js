// task-svc / auth-svc capacity steps with exact accounting.
//
//   k6 run -e MODE=task|dir|login|me|mixed -e RPS=85 -e WARM=15 -e HOLD=40 \
//          -e LT_USERS=users.json --summary-trend-stats "med,p(95),p(99),max" exec2.js
//
// Differences from exec-task-svc.js / exec-auth-svc.js (which stay as they were):
//   * a gradual warm-up ramp (0 -> RPS over WARM seconds) precedes the measured hold; only requests
//     issued during the HOLD phase are counted, so warm-up and the setup logins never dilute a rate;
//   * every request is counted by endpoint and status class (200 / 429 / 503 / other), so "shed"
//     (a fast 503 service_overloaded) is separated from real failures;
//   * p50 / p95 / p99 per endpoint.
//
// MODE=mixed (RPS is the TOTAL rate) uses this weighting, chosen to resemble the read-dominated
// profile in blisswork.js but restricted to task-svc and auth-svc:
//   40% inbox, 10% sticky, 10% task detail, 15% directory, 10% /auth/me, 5% login, 10% task create (write)
import http from "k6/http";
import exec from "k6/execution";
import { Trend, Counter } from "k6/metrics";

const AUTH = __ENV.AUTH_BASE || "http://127.0.0.1:8001";
const TASK = __ENV.TASK_BASE || "http://127.0.0.1:8002";
const ORIGIN = __ENV.ORIGIN || "http://localhost:5173";
const PASSWORD = __ENV.LT_PASSWORD || "LoadTest12345!";
const MODE = __ENV.MODE || "task";
const RPS = Number(__ENV.RPS || 50);
const WARM = Number(__ENV.WARM || 15);
const HOLD = Number(__ENV.HOLD || 40);
const USERS = JSON.parse(open(__ENV.LT_USERS));
// TASK_BASES / AUTH_BASES: comma-separated replica URLs, round-robined per request (a simple load balancer).
const TASKS = (__ENV.TASK_BASES || TASK).split(",");
const AUTHS = (__ENV.AUTH_BASES || AUTH).split(",");

const EPS = ["inbox", "sticky", "detail", "dir", "me", "login", "create"];
const T = {}, C = {};
for (const e of EPS) {
  T[e] = new Trend(`lat_${e}`, true);
  for (const s of ["200", "429", "503", "other"]) C[`${e}_${s}`] = new Counter(`n_${e}_${s}`);
}
const cls = (r) => (r.status === 200 || r.status === 201 ? "200" : r.status === 429 ? "429" : r.status === 503 ? "503" : "other");
const rec = (e, r) => { if (exec.scenario.name !== "hold") return; T[e].add(r.timings.duration); C[`${e}_${cls(r)}`].add(1); };
const pick = (a) => a[Math.floor(Math.random() * a.length)];
const xff = () => `198.51.${Math.floor(Math.random() * 200)}.${Math.floor(Math.random() * 250) + 1}`;

export const options = {
  scenarios: {
    warm: { executor: "ramping-arrival-rate", startRate: 1, timeUnit: "1s", preAllocatedVUs: 100, maxVUs: 1500,
            stages: [{ target: RPS, duration: `${WARM}s` }], exec: "iter" },
    hold: { executor: "constant-arrival-rate", rate: RPS, timeUnit: "1s", duration: `${HOLD}s`, startTime: `${WARM}s`,
            preAllocatedVUs: 200, maxVUs: 2000, exec: "iter" },
  },
};

export function setup() {
  const sess = [];
  for (let i = 0; i < USERS.length; i++) {
    const res = http.post(`${AUTHS[0]}/auth/login`, JSON.stringify({ email: USERS[i], password: PASSWORD }),
      { headers: { "Content-Type": "application/json", Origin: ORIGIN, "X-Forwarded-For": `198.51.100.${(i % 250) + 1}` } });
    if (res.status !== 200) continue;
    const tok = res.json("accessToken"), me = res.json("user.id");
    let taskId = null;
    const inbox = http.get(`${TASKS[0]}/api/v1/tasks/inbox?limit=3`, { headers: { Authorization: `Bearer ${tok}`, Origin: ORIGIN } });
    if (inbox.status === 200) { const b = inbox.json(); if (b && b.length) taskId = b[0].taskId; }
    sess.push({ tok, me, taskId, email: USERS[i] });
  }
  return { sess };
}

const H = (s) => ({ headers: { Authorization: `Bearer ${s.tok}`, Origin: ORIGIN, "X-Forwarded-For": xff() } });

function one(kind, d) {
  const s = pick(d.sess);
  switch (kind) {
    case "inbox": rec("inbox", http.get(`${pick(TASKS)}/api/v1/tasks/inbox`, H(s))); break;
    case "sticky": rec("sticky", http.get(`${pick(TASKS)}/api/v1/tasks/sticky`, H(s))); break;
    case "detail": if (s.taskId) rec("detail", http.get(`${pick(TASKS)}/api/v1/tasks/${s.taskId}/detail`, H(s))); else rec("inbox", http.get(`${pick(TASKS)}/api/v1/tasks/inbox`, H(s))); break;
    case "dir": rec("dir", http.get(`${pick(AUTHS)}/auth/directory`, H(s))); break;
    case "me": rec("me", http.get(`${pick(AUTHS)}/auth/me`, H(s))); break;
    case "login": {
      const e = pick(USERS);
      rec("login", http.post(`${pick(AUTHS)}/auth/login`, JSON.stringify({ email: e, password: PASSWORD }),
        { headers: { "Content-Type": "application/json", Origin: ORIGIN, "X-Forwarded-For": xff() } }));
      break;
    }
    case "create": {
      const p = H(s); p.headers["Content-Type"] = "application/json";
      rec("create", http.post(`${pick(TASKS)}/api/v1/tasks`, JSON.stringify({ taskTitle: "Load task", title: "Project", description: "Load generated task", assigneeIds: [s.me] }), p));
      break;
    }
  }
}

const MIX = [["inbox", 0.40], ["sticky", 0.10], ["detail", 0.10], ["dir", 0.15], ["me", 0.10], ["login", 0.05], ["create", 0.10]];
function mixed() { let r = Math.random(), a = 0; for (const [k, w] of MIX) { a += w; if (r < a) return k; } return "inbox"; }

export function iter(d) {
  // Warm-up (scenario "warm") exercises the same paths but rec() ignores it.
  const k = MODE === "mixed" ? mixed() : MODE === "task" ? (Math.random() < 0.7 ? "inbox" : "sticky") : MODE;
  one(k, d);
}
