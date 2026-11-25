"""A fake async DB connection that answers the exact SQL the REAL Python Cryptor issues
against `org_keys`, so the real, deployed crypto.py code runs end to end (key creation,
rotation, unwrap, decrypt) with no database. Shared by the generator and the verifier."""
import hashlib, re
from types import SimpleNamespace


class _Row(SimpleNamespace):
    pass


class _Result:
    def __init__(self, rows=(), scalar=None):
        self._rows, self._scalar = list(rows), scalar

    def first(self):
        return self._rows[0] if self._rows else None

    def scalar(self):
        return self._scalar


class FakeConn:
    """No `sync_session`/`sync_connection`: the Cryptor then cannot observe commit/rollback
    and (by design) does not cache a freshly generated key."""

    def __init__(self, rows=None):
        # (org, version) -> {"wrapped": bytes, "retired": bool}
        self.rows = rows if rows is not None else {}
        self.locks = []
        self.statements = []

    async def execute(self, clause, params=None):
        sql = " ".join(str(clause).split())
        p = params or {}
        self.statements.append(sql)
        if sql.startswith("SELECT pg_advisory_xact_lock(hashtext(:k))"):
            self.locks.append(p["k"])
            return _Result()
        org = p.get("o")
        live = sorted((v for (o, v), r in self.rows.items() if o == org and not r["retired"]), reverse=True)
        if sql == "SELECT key_version, wrapped_dek FROM org_keys WHERE org_id = :o AND retired_at IS NULL ORDER BY key_version DESC LIMIT 1":
            return _Result([_Row(key_version=live[0], wrapped_dek=self.rows[(org, live[0])]["wrapped"])] if live else [])
        if sql == "SELECT wrapped_dek FROM org_keys WHERE org_id = :o AND key_version = :v":
            r = self.rows.get((org, p["v"]))
            return _Result([_Row(wrapped_dek=r["wrapped"])] if r else [])
        if sql == "SELECT key_version, wrapped_dek FROM org_keys WHERE org_id = :o AND key_version = :v":
            r = self.rows.get((org, p["v"]))
            return _Result([_Row(key_version=p["v"], wrapped_dek=r["wrapped"])] if r else [])
        if sql == "SELECT key_version FROM org_keys WHERE org_id = :o AND retired_at IS NULL ORDER BY key_version DESC LIMIT 1":
            return _Result([_Row(key_version=live[0])] if live else [])
        if sql == "SELECT COALESCE(MAX(key_version), 0) FROM org_keys WHERE org_id = :o":
            return _Result(scalar=max((v for (o, v) in self.rows if o == org), default=0))
        if sql.startswith("INSERT INTO org_keys (org_id, key_version, wrapped_dek) VALUES (:o, :v, :w)"):
            key = (org, p["v"])
            if key in self.rows:
                if "ON CONFLICT (org_id, key_version) DO NOTHING" in sql:
                    return _Result()
                raise RuntimeError("duplicate key")
            self.rows[key] = {"wrapped": bytes(p["w"]), "retired": False}
            return _Result()
        if sql == "UPDATE org_keys SET retired_at = now() WHERE org_id = :o AND key_version = :v AND retired_at IS NULL":
            if (org, p["v"]) in self.rows:
                self.rows[(org, p["v"])]["retired"] = True
            return _Result()
        raise AssertionError(f"FakeConn: unexpected SQL from the Cryptor: {sql}")


def settings(kek):
    """The settings object build_cryptor reads (names exactly as services/*/config.py)."""
    return SimpleNamespace(
        data_kek_provider="dev",
        data_master_passphrase=kek["passphrase"],
        data_master_salt=kek["salt"],
        data_kek_version=kek["version"],
        data_blind_index_key=kek["blind_index_secret"],
        data_dek_cache_ttl_seconds=300.0,
    )


def file_sha256(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()
