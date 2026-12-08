// auth-svc isolation under a login surge: login (Argon2), directory read, and a cheap
// token-validated endpoint (/auth/me) run CONCURRENTLY at independent constant arrival rates.
// The question it answers: while logins are overloaded, do the other endpoints stay responsive?
//
//   k6 run -e LOGIN_RPS=20 -e DIR_RPS=40 -e ME_RPS=40 -e HOLD=40s -e LT_USERS=users.json exec-auth-isolation.js
import http from "k6/http";
import { Trend, Counter } from "k6/metrics";

const AUTH = __ENV.AUTH_BASE || "http://127.0.0.1:8001";
const ORIGIN = __ENV.ORIGIN || "http://localhost:5173";
const PASSWORD = __ENV.LT_PASSWORD || "LoadTest12345!";
const HOLD = __ENV.HOLD || "40s";
const USERS = JSON.parse(open(__ENV.LT_USERS));
const LOGIN_RPS = Number(__ENV.LOGIN_RPS || 0), DIR_RPS = Number(__ENV.DIR_RPS || 0), ME_RPS = Number(__ENV.ME_RPS || 0);

const T = { login: new Trend("lat_login", true), dir: new Trend("lat_dir", true), me: new Trend("lat_me", true) };
const C = {};
for (const k of ["login", "dir", "me"]) for (const s of ["200", "401", "429", "503", "other"]) C[`${k}_${s}`] = new Counter(`n_${k}_${s}`);
const count = (k, r) => { const s = String(r.status); C[`${k}_${["200", "401", "429", "503"].includes(s) ? s : "other"}`].add(1); };

function scenario(exec, rate) {
  return { executor: "constant-arrival-rate", rate, timeUnit: "1s", duration: HOLD, preAllocatedVUs: 100, maxVUs: 1500, exec };
}
const scenarios = {};
if (LOGIN_RPS) scenarios.login = scenario("login", LOGIN_RPS);
if (DIR_RPS) scenarios.dir = scenario("dir", DIR_RPS);
if (ME_RPS) scenarios.me = scenario("me", ME_RPS);
export const options = { scenarios };

const fwd = () => `198.51.${Math.floor(Math.random() * 200)}.${Math.floor(Math.random() * 250) + 1}`;

export function setup() {
  const tokens = [];
  for (let i = 0; i < Math.min(USERS.length, 60); i++) {
    const res = http.post(`${AUTH}/auth/login`, JSON.stringify({ email: USERS[i], password: PASSWORD }),
      { headers: { "Content-Type": "application/json", Origin: ORIGIN, "X-Forwarded-For": `198.51.100.${(i % 250) + 1}` } });
    if (res.status === 200) tokens.push(res.json("accessToken"));
  }
  return { tokens };
}

export function login() {
  const res = http.post(`${AUTH}/auth/login`, JSON.stringify({ email: USERS[Math.floor(Math.random() * USERS.length)], password: PASSWORD }),
    { headers: { "Content-Type": "application/json", Origin: ORIGIN, "X-Forwarded-For": fwd() } });
  T.login.add(res.timings.duration); count("login", res);
}
export function dir(d) {
  const res = http.get(`${AUTH}/auth/directory`, { headers: { Authorization: `Bearer ${d.tokens[Math.floor(Math.random() * d.tokens.length)]}`, Origin: ORIGIN, "X-Forwarded-For": fwd() } });
  T.dir.add(res.timings.duration); count("dir", res);
}
export function me(d) {
  const res = http.get(`${AUTH}/auth/me`, { headers: { Authorization: `Bearer ${d.tokens[Math.floor(Math.random() * d.tokens.length)]}`, Origin: ORIGIN, "X-Forwarded-For": fwd() } });
  T.me.add(res.timings.duration); count("me", res);
}
