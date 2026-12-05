"""Sandbox helper for migration-selftest.sh (runs inside the billing test image; never touches production).
  seed   <host> <port> <superuser_pw> <app_pw> <migrations_dir> <db> [<db> ...]   create DBs owned by role billing_app at the 0011 state (via the REAL runner)
  runner <host> <port> <app_pw> <migrations_dir> <db>                              run the REAL runner over the full directory as billing_app
"""
import asyncio, shutil, sys, tempfile, uuid
from pathlib import Path
import asyncpg


async def _engine(app_dsn, mig_dir):
    from app import db
    from app.config import settings
    settings.billing_database_url = app_dsn
    db.MIGRATIONS_DIR = Path(mig_dir)
    await db.dispose_engine()
    try:
        await db.run_migrations()
    finally:
        await db.dispose_engine()


async def seed(host, port, su_pw, app_pw, mig_dir, dbs):
    pre = Path(tempfile.mkdtemp())
    for f in sorted(Path(mig_dir).glob("*.sql")):
        if f.name < "0012":
            shutil.copy(f, pre / f.name)
    admin = await asyncpg.connect(f"postgresql://postgres:{su_pw}@{host}:{port}/postgres")
    for name in dbs:
        await admin.execute(f'CREATE DATABASE "{name}" OWNER billing_app')
        c = await asyncpg.connect(f"postgresql://postgres:{su_pw}@{host}:{port}/{name}")
        await c.execute("CREATE EXTENSION IF NOT EXISTS citext; ALTER SCHEMA public OWNER TO billing_app;")
        await c.close()
        await _engine(f"postgresql://billing_app:{app_pw}@{host}:{port}/{name}", pre)
        a = await asyncpg.connect(f"postgresql://billing_app:{app_pw}@{host}:{port}/{name}")
        org, usr = uuid.uuid4(), uuid.uuid4()
        await a.execute(
            "INSERT INTO support_donations (id, org_id, user_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt, payment_provider) "
            "VALUES ($1,$2,$3,1,9000,90,'pending','legacy1','rc1','razorpay'), ($4,$2,$3,5,45000,90,'pending','legacy2','rc2','razorpay')",
            uuid.uuid4(), org, usr, uuid.uuid4())
        await a.close()
        print("seeded", name)
    await admin.close()


if __name__ == "__main__":
    mode = sys.argv[1]
    if mode == "seed":
        host, port, su_pw, app_pw, mig_dir, *dbs = sys.argv[2:]
        asyncio.run(seed(host, port, su_pw, app_pw, mig_dir, dbs))
    elif mode == "runner":
        host, port, app_pw, mig_dir, name = sys.argv[2:]
        asyncio.run(_engine(f"postgresql://billing_app:{app_pw}@{host}:{port}/{name}", mig_dir))
