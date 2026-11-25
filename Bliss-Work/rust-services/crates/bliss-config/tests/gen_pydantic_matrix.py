#!/usr/bin/env python3
"""How the REAL pydantic-settings (the version the Python services run) parses environment
strings into int / float / bool / str, and how the real sticky-svc `Settings` behaves in
production. Run inside the legacy sticky-svc image:

    gen_pydantic_matrix.py OUT.json
"""
import json, os, sys, importlib.metadata as md
from pydantic import ValidationError
from pydantic_settings import BaseSettings, SettingsConfigDict


class M(BaseSettings):
    model_config = SettingsConfigDict(env_file=None, extra="ignore")
    i: int = -999
    f: float = -999.0
    b: bool = False
    s: str = "DEFAULT"


INTS = ["12", "-5", "+7", " 12 ", "12 ", "\t12\n", "1_000", "0x10", "1e3", "12.0", "12.5", "", " ", "٣", "1,000", "１２", "9223372036854775807",
        "9223372036854775808", "99999999999999999999", "-0", "007", "1_0_0", "_1", "1__0", "0b1", "1.", ".5", "--1", "+-1", "٣٤", "12abc", "inf", "True",
        "12.00", "12.0e0", "-12.0", "+12.0", "0.0", "1_2.0", "12.0 ", "  12.0", "12.10", "00012.000", "12.0_0", "1.0e1", "1e0", "12.0.0", "0.5", "-0.0", "1_000.0", "12.", "12.000000000000000000000", "9007199254740993.0", "1e+3", "0e0", "٣.٠", "٣.0", "12.٠"]
FLOATS = ["1.5", "1", "1e3", "1E3", ".5", "5.", "inf", "-inf", "nan", "Infinity", "-Infinity", "1_0.5", " 1.5 ", "1,5", "0x1p3", "+1.5", "1e400",
          "1e-400", "", " ", "-0.0", "1__0", "１．５", "1.5.5", "e5", "1e", "NaN", "INF", "+inf", "0.1", "123456789012345678901234567890",
          "-nan", "+nan", "infinit", "infinity ", "1e+5", "1E-5", "1_e5", "1e1_0", "1_.5", "1._5", "_1.5", "+-1.5", "++1.5", "1.5e", "٣.٥", "1e5.0", "0e0", "-.5", "+.5e1", "1.e2",
          "in_f", "na_n", "inf_", "-_inf", "_inf", "infinity_", "i nf", " nan ", "\t-inf\n", "1e5_", "1_", "0_0", "00.5", "-0", "+0", "1e+", "1e-"]
BOOLS = ["true", "True", "TRUE", "t", "T", "yes", "Yes", "y", "Y", "on", "On", "ON", "1", "0", "false", "False", "f", "F", "no", "n", "off", "Off", " true ",
         "off ", "2", "-1", "", " ", "maybe", "truee", "tr", "yess", "enabled", "none", "null", "1.0", "0.0"]
STRS = ["", " ", "plain", " padded ", "ünï日本語", "a\nb", "=", "'quoted'", '"dq"', "null", "None"]


def run(field, value):
    os.environ.pop("I", None); os.environ.pop("F", None); os.environ.pop("B", None); os.environ.pop("S", None)
    if value is not None:
        os.environ[field.upper()] = value
    try:
        v = getattr(M(), field)
    except ValidationError as e:
        return {"ok": False, "error_type": e.errors()[0]["type"]}
    if isinstance(v, float):
        import math
        v = {"nan": True} if math.isnan(v) else ({"inf": 1 if v > 0 else -1} if math.isinf(v) else repr(v))
    return {"ok": True, "value": v}


out = {"pydantic_settings": md.version("pydantic-settings"), "pydantic": md.version("pydantic"), "int": [], "float": [], "bool": [], "str": [],
       "unset": {f: run(f, None) for f in "ifbs"}}
for kind, field, vals in (("int", "i", INTS), ("float", "f", FLOATS), ("bool", "b", BOOLS), ("str", "s", STRS)):
    for v in vals:
        out[kind].append({"input": v, **run(field, v)})

# Case-insensitive names: pydantic-settings matches environment variable NAMES case-insensitively.
os.environ.pop("I", None)
case_results = {}
for name in ("i", "I", "iI"):
    for k in ("I", "i"):
        os.environ.pop(k, None)
    os.environ[name] = "41"
    try:
        case_results[name] = M().i
    except ValidationError:
        case_results[name] = "error"
out["name_case"] = case_results
os.environ.pop("iI", None); os.environ.pop("i", None); os.environ.pop("I", None)

# The real production validator of sticky-svc (message text + which problems are reported).
sys.path.insert(0, "/app")
from app.config import Settings

prod = []
for env in (
    {"TB_ENV": "development"},
    {"TB_ENV": "production"},
    {"TB_ENV": " Prod "},
    {"TB_ENV": "production", "STICKY_DATABASE_URL": "postgresql://u:p@db/x?sslmode=verify-full", "STICKY_INTERNAL_TOKEN": "t"},
    {"TB_ENV": "production", "STICKY_DATABASE_URL": "postgresql://u:taskboard_dev_pw@db/x?sslmode=verify-full", "STICKY_INTERNAL_TOKEN": "t"},
    {"TB_ENV": "production", "STICKY_DATABASE_URL": "postgresql://u:p@db/x", "STICKY_INTERNAL_TOKEN": ""},
):
    for k in list(os.environ):
        if k.startswith("STICKY_") or k == "TB_ENV":
            del os.environ[k]
    os.environ.update(env)
    try:
        s = Settings()
        prod.append({"env": env, "ok": True, "port": s.port})
    except ValidationError as e:
        prod.append({"env": env, "ok": False, "message": str(e.errors()[0]["ctx"]["error"]) if e.errors()[0].get("ctx") else e.errors()[0]["msg"]})
out["production"] = prod

# Exhaustive differential over a small alphabet: EVERY string up to MAX_LEN built from ALPHABET is
# parsed as int and as float by the real pydantic; only accepted ones are stored (all others are
# rejections). This pins the underscore / sign / exponent grammar without guessing it.
import itertools, math
ALPHABET, MAX_LEN = "10_.e+-", 5
for k in "IFBS":
    os.environ.pop(k, None)
fuzz = {"alphabet": ALPHABET, "max_len": MAX_LEN, "total": 0, "int": {}, "float": {}}
for n in range(1, MAX_LEN + 1):
    for tup in itertools.product(ALPHABET, repeat=n):
        text = "".join(tup)
        fuzz["total"] += 1
        for field, key in (("i", "int"), ("f", "float")):
            os.environ[field.upper()] = text
            try:
                v = getattr(M(), field)
            except ValidationError:
                os.environ.pop(field.upper(), None)
                continue
            os.environ.pop(field.upper(), None)
            if isinstance(v, float):
                v = {"nan": True} if math.isnan(v) else ({"inf": 1 if v > 0 else -1} if math.isinf(v) else repr(v))
            fuzz[key][text] = v
out["fuzz"] = fuzz
json.dump(out, open(sys.argv[1], "w"), indent=1, ensure_ascii=True)
print({k: len(v) for k, v in out.items() if isinstance(v, list)}, out["pydantic_settings"], out["pydantic"])
