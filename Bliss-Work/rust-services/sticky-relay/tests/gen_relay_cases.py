#!/usr/bin/env python3
"""Deterministic input corpus for the legacy-Go oracle (oracle_go/main.go). Pure data."""
import json, random, sys

rnd = random.Random(20261117)
NASTY = ["", "a", "plain", "with space", "tab\there", "quote\"q", "back\\slash", "<tag>&amp;", "line\nbreak", "ctl\x01\x1f", "del\x7f",
         "ls ps ", "café", "日本語", "emoji\U0001F600", "nul\x00inside", "x" * 300, "u+ffff￿", "\u0000"]

def uid(): return "%08x-%04x-4%03x-a%03x-%012x" % (rnd.getrandbits(32), rnd.getrandbits(16), rnd.getrandbits(12), rnd.getrandbits(12), rnd.getrandbits(48))

def pin(org, who, attempts, task="t"): return {"taskId": task, "orgId": org, "assigneeId": who, "attempts": attempts}

plan = [
    {"name": "empty", "pins": []},
    {"name": "single_due", "pins": [pin("o", "a", 1)]},
    {"name": "last_allowed_nudge", "pins": [pin("o", "a", 12)]},
    {"name": "past_cap", "pins": [pin("o", "a", 13)]},
    {"name": "zero_and_negative_attempts", "pins": [pin("o", "a", 0), pin("o", "b", -5)]},
    {"name": "group_by_person_and_org", "pins": [pin("o1", "a", 1), pin("o1", "a", 2), pin("o2", "a", 1)]},
    {"name": "any_due_nudges_all_counted", "pins": [pin("o", "a", 13), pin("o", "a", 1), pin("o", "a", 20)]},
    {"name": "all_past_cap_in_group", "pins": [pin("o", "a", 13), pin("o", "a", 99)]},
    {"name": "empty_ids_skipped", "pins": [pin("", "a", 1), pin("o", "", 1), pin("", "", 1), pin("o", "a", 1)]},
    {"name": "order_preserved", "pins": [pin("o", "z", 1), pin("o", "m", 1), pin("o", "a", 1), pin("o", "m", 2)]},
    {"name": "nul_in_ids", "pins": [pin("o\x00x", "a", 1), pin("o", "x\x00a", 1), pin("o", "a", 1)]},
    {"name": "unicode_ids", "pins": [pin("é", "日本", 1), pin("é", "日本", 3)]},
    {"name": "int64_attempts", "pins": [pin("o", "a", 9223372036854775807), pin("o", "b", -9223372036854775808)]},
]
for i in range(300):
    orgs = [uid() for _ in range(rnd.randint(1, 4))]
    people = [uid() for _ in range(rnd.randint(1, 6))]
    pins = [pin(rnd.choice(orgs), rnd.choice(people), rnd.choice([0, 1, 2, 5, 11, 12, 13, 14, 40]), task=uid()) for _ in range(rnd.randint(0, 40))]
    plan.append({"name": f"random_{i}", "pins": pins})

NOWS = ["2026-11-17T10:00:00.123456789Z", "2026-11-17T10:00:00Z", "2026-11-17T10:00:00.9999999Z", "2026-11-17T10:00:00.0005Z", "1999-12-31T23:59:59.999Z", "2100-02-28T00:00:00.001Z"]
emit = []
for i, now in enumerate(NOWS):
    emit.append({"name": f"now_{i}", "now": now, "refreshes": [{"orgId": uid(), "assigneeId": uid(), "pinCount": rnd.randint(1, 50)}]})
emit.append({"name": "nasty_ids", "now": NOWS[0], "refreshes": [{"orgId": n, "assigneeId": n, "pinCount": 1} for n in NASTY]})
emit.append({"name": "counts", "now": NOWS[0], "refreshes": [{"orgId": "o", "assigneeId": "a", "pinCount": c} for c in (0, 1, 7, 100, 2147483647, 9223372036854775807)]})
emit.append({"name": "batch_order", "now": NOWS[1], "refreshes": [{"orgId": "o", "assigneeId": uid(), "pinCount": i} for i in range(25)]})

COUNTS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 16, 17, 24, 32, 50, 64, 100, 128, 255, 1000]
KEYS = list(NASTY) + [uid() for _ in range(1200)] + ["%d" % rnd.getrandbits(rnd.randint(1, 63)) for _ in range(200)] + ["".join(chr(rnd.randint(1, 0x2fff)) for _ in range(rnd.randint(1, 20))) for _ in range(200)]

def rfc():
    base = ["2026-11-17T10:00:00Z", "2026-11-17T10:00:00.5Z", "2026-11-17T10:00:00.123456789Z", "2026-11-17T10:00:00+05:30", "2026-11-17T10:00:00-08:00",
            "2026-11-17T10:00:00,5Z", "2026-11-17T10:00:00.Z", "2026-11-17T10:00:00.1234567890123Z", "2024-02-29T00:00:00Z", "2023-02-29T00:00:00Z", "2026-02-30T10:00:00Z",
            "2026-13-01T10:00:00Z", "2026-00-10T10:00:00Z", "2026-11-00T10:00:00Z", "2026-11-31T10:00:00Z", "2026-11-17T24:00:00Z", "2026-11-17T23:60:00Z",
            "2026-11-17T23:59:60Z", "2026-11-17T23:59:59Z", "2026-11-17t10:00:00Z", "2026-11-17T10:00:00z", "2026-11-17 10:00:00Z", "2026-11-17T10:00:00",
            "2026-11-17T10:00Z", "2026-11-17", "", " 2026-11-17T10:00:00Z", "2026-11-17T10:00:00Z ", "2026-11-17T10:00:00+0530", "2026-11-17T10:00:00+05",
            "2026-11-17T10:00:00+24:00", "2026-11-17T10:00:00+25:00", "2026-11-17T10:00:00+05:60", "2026-11-17T10:00:00+05:61", "2026-11-17T10:00:00-00:00", "2026-11-17T10:00:00+00:00",
            "0000-01-01T00:00:00Z", "9999-12-31T23:59:59Z", "10000-01-01T00:00:00Z", "0001-01-01T00:00:00Z", "26-11-17T10:00:00Z", "2026-1-17T10:00:00Z", "2026-11-7T10:00:00Z",
            "2026-11-17T1:00:00Z", "2026-11-17T10:0:00Z", "2026-11-17T10:00:0Z", "٢026-11-17T10:00:00Z", "2026-11-17T10:00:00.5", "2026-11-17T10:00:00.5+01:00",
            "2026-11-17T10:00:00Z\x00", "2026-11-17T10:00:00ZZ", "2026-11-17T10:00:00+05:30:00", "2026-11-17T10:00:00 +05:30", "2026-W46-1T10:00:00Z",
            "2026-11-17T10:00:00.١Z", "+2026-11-17T10:00:00Z", "-2026-11-17T10:00:00Z", "2026-11-17T10:00:00+5:30", "2026-11-17T10:00:00+05:3", "2026-11-17T10:00:00.5,5Z"]
    out = list(base)
    chars = "0123456789TZz:-+. ,t"
    for _ in range(1500):
        s = list(rnd.choice(base[:12]))
        for _ in range(rnd.randint(1, 3)):
            op = rnd.random()
            i = rnd.randrange(len(s) + 1)
            if op < 0.4 and s: s[min(i, len(s) - 1)] = rnd.choice(chars)
            elif op < 0.7: s.insert(i, rnd.choice(chars))
            elif s: del s[min(i, len(s) - 1)]
        out.append("".join(s))
    return out

def wire(pins): return json.dumps(pins, separators=(",", ":"))
good = {"taskId": "t1", "orgId": "o1", "assigneeId": "a1", "openedAt": "2026-11-17T10:00:00Z", "deliveryAttempts": 2}
http = [
    {"name": "ok_two_pins", "status": 200, "body": wire([good, {**good, "taskId": "t2", "deliveryAttempts": 12}])},
    {"name": "ok_empty_array", "status": 200, "body": "[]"},
    {"name": "ok_null", "status": 200, "body": "null"},
    {"name": "ok_unparseable_openedAt_row_skipped", "status": 200, "body": wire([good, {**good, "taskId": "bad", "openedAt": "yesterday"}, {**good, "taskId": "t3"}])},
    {"name": "ok_openedAt_with_fraction_and_offset", "status": 200, "body": wire([{**good, "openedAt": "2026-11-17T10:00:00.123456+05:30"}])},
    {"name": "ok_missing_fields_default", "status": 200, "body": '[{"taskId":"t"}]'},
    {"name": "ok_missing_openedAt_skipped", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","deliveryAttempts":1}]'},
    {"name": "ok_null_fields", "status": 200, "body": '[{"taskId":null,"orgId":null,"assigneeId":null,"openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":null}]'},
    {"name": "ok_unknown_fields_ignored", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1,"extra":{"x":[1,2]}}]'},
    {"name": "ok_trailing_garbage_ignored", "status": 200, "body": wire([good]) + " garbage"},
    {"name": "ok_trailing_second_value_ignored", "status": 200, "body": wire([good]) + wire([good])},
    {"name": "ok_leading_whitespace", "status": 200, "body": " \n\t" + wire([good])},
    {"name": "ok_duplicate_keys_last_wins", "status": 200, "body": '[{"taskId":"a","taskId":"b","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1}]'},
    {"name": "ok_case_insensitive_keys", "status": 200, "body": '[{"TASKID":"t","OrgId":"o","ASSIGNEEID":"a","openedat":"2026-11-17T10:00:00Z","DeliveryAttempts":3}]'},
    {"name": "ok_escaped_strings", "status": 200, "body": '[{"taskId":"t\\u00e9\\n","orgId":"o","assigneeId":"\\ud83d\\ude00","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1}]'},
    {"name": "ok_attempts_negative_and_big", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":-3},{"taskId":"t","orgId":"o","assigneeId":"b","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":9223372036854775807}]'},
    {"name": "err_attempts_float", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1.5}]'},
    {"name": "err_attempts_exponent", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1e2}]'},
    {"name": "err_attempts_string", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":"2"}]'},
    {"name": "err_attempts_overflow", "status": 200, "body": '[{"taskId":"t","orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":9223372036854775808}]'},
    {"name": "err_taskId_number", "status": 200, "body": '[{"taskId":5,"orgId":"o","assigneeId":"a","openedAt":"2026-11-17T10:00:00Z","deliveryAttempts":1}]'},
    {"name": "err_object_not_array", "status": 200, "body": '{"pins":[]}'},
    {"name": "err_array_of_non_objects", "status": 200, "body": '[1,2]'},
    {"name": "err_truncated", "status": 200, "body": wire([good])[:-3]},
    {"name": "err_empty_body", "status": 200, "body": ""},
    {"name": "err_not_json", "status": 200, "body": "<html>oops</html>"},
    {"name": "err_403", "status": 403, "body": '{"error":{"code":"forbidden","message":"forbidden","requestId":"r"}}'},
    {"name": "err_500_short", "status": 500, "body": "boom"},
    {"name": "err_500_long_snippet_cut_at_512", "status": 500, "body": "x" * 2000},
    {"name": "err_422", "status": 422, "body": '{"error":{"code":"validation_error","message":"invalid request","requestId":"r","details":[{"field":"limit","message":"x"}]}}'},
    {"name": "err_204_no_content", "status": 204, "body": ""},
    {"name": "err_201", "status": 201, "body": "[]"},
    {"name": "err_404_empty", "status": 404, "body": ""},
    {"name": "err_503_utf8_snippet_cut_midchar", "status": 503, "body": "é" * 400},
    {"name": "err_503_euro_snippet_cut_inside_a_3_byte_char", "status": 503, "body": chr(0x20AC) * 200},
    {"name": "err_502_four_byte_snippet_cut_inside_char", "status": 502, "body": chr(0x1F600) * 150},
]
for params in ((300, 100), (60, 1), (1, 500), (0, 0), (86400, 7)):
    http.append({"name": f"query_{params[0]}_{params[1]}", "status": 200, "body": "[]", "older_than_s": params[0], "limit": params[1]})
http.append({"name": "query_subsecond_truncates", "status": 200, "body": "[]", "older_than_ns": 1999999999, "limit": 5})

json.dump({"plan": plan, "emit": emit, "partition_counts": COUNTS, "keys": KEYS, "rfc3339": rfc(), "http": http}, sys.stdout, ensure_ascii=True)
