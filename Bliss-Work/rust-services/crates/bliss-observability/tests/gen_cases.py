#!/usr/bin/env python3
"""The shared log-line cases both oracles render. Pure data, deterministic.

Each case: {name, secs, nanos, level, msg, fields: [[key, value], ...], context: {...}}.
`fields` is ordered. Values are JSON values (scalars, arrays, objects).
"""
import json, sys

ESCAPES = "quote\" back\\slash tab\t nl\n cr\r bell\x07 bs\x08 ff\x0c nul\x00 unit\x1f del\x7f lt< gt> amp& ls  ps  snow☃ eé cjk日本 emoji\U0001F600 bmp-edge￿"

def case(name, msg="hello", level="info", fields=(), secs=1794909600, nanos=123456789, context=None):
    return {"name": name, "secs": secs, "nanos": nanos, "level": level, "msg": msg,
            "fields": [list(f) for f in fields], "context": context or {}}

CASES = [
    case("plain"),
    case("each_level_debug", level="debug"), case("each_level_info", level="info"),
    case("each_level_warn", level="warn"), case("each_level_error", level="error"),
    case("critical", level="critical"),
    case("nanos_zero", nanos=0), case("nanos_millis_only", nanos=120000000), case("nanos_micros", nanos=123456000),
    case("nanos_one", nanos=1), case("nanos_999", nanos=999999999), case("nanos_500000", nanos=500000),
    case("epoch", secs=0, nanos=0), case("leap_day", secs=1709208000), case("year_2100", secs=4102444800, nanos=5),
    case("end_of_year", secs=1798761599, nanos=999999999), case("before_1970", secs=-1, nanos=500000000),
    case("string_field", fields=[("k", "v")]),
    case("many_fields", fields=[("a", 1), ("b", "two"), ("c", 3.5), ("d", True), ("e", False), ("f", None), ("g", -7)]),
    case("empty_msg", msg=""), case("unicode_msg", msg="héllo 日本語 \U0001F600"),
    case("escapes_in_msg", msg=ESCAPES), case("escapes_in_value", fields=[("v", ESCAPES)]),
    case("escapes_in_key", fields=[(ESCAPES, "x")]),
    case("key_looks_like_builtin", fields=[("msg", "m2"), ("level", "l2"), ("time", "t2"), ("event", "e2"), ("timestamp", "ts2")]),
    case("kwargs_named_level_timestamp_msg", fields=[("level", "l2"), ("timestamp", "ts2"), ("msg", "m2"), ("z", 1)]),
    case("nested_html_and_escapes", fields=[("o", {"<k>&": "<v>&\u2028\u2029\u007f\u0008\u000c\u0001", "b": ["\n", 1e21, 1e-7, 0.5, -0.0]})]),
    case("ints", fields=[("zero", 0), ("neg", -1), ("max_i64", 9223372036854775807), ("min_i64", -9223372036854775808), ("big_u64", 18446744073709551615)]),
    case("floats_plain", fields=[("a", 1.5), ("b", 0.1), ("c", 100.0), ("d", -0.5), ("e", 123456789.123), ("f", 1.0)]),
    case("floats_edge", fields=[("a", 1e20), ("b", 1e21), ("c", 1e22), ("d", 1.5e300), ("e", 1e-6), ("f", 1e-7), ("g", 1.5e-9), ("h", 5e-324), ("i", 1e15), ("j", 1e16), ("k", 1e17), ("l", 123456789012345678.0), ("m", 0.0001), ("n", 0.00001), ("o", -0.0), ("p", 0.3), ("q", 2.5e-5), ("r", 1.7976931348623157e308)]),
    case("long_string", fields=[("v", "x" * 5000)]),
    case("request_id_context", context={"request_id": "abc123"}),
    case("request_id_kwarg_wins", fields=[("request_id", "from-kwarg")], context={"request_id": "from-ctx"}),
    case("nested", fields=[("obj", {"b": 1, "a": [1, 2.5, "x", None, True], "c": {"z": 0, "y": "é"}}), ("list", [])]),
    case("nested_empty", fields=[("obj", {}), ("list", [[], [[]]])]),
]
json.dump(CASES, sys.stdout, ensure_ascii=True)
