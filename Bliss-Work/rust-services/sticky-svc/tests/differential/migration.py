import asyncio
import sys

sys.path.insert(0, "/app")


async def main() -> None:
    from app.db import init_engine, run_migrations, dispose_engine

    init_engine()
    await run_migrations()
    await dispose_engine()


asyncio.run(main())
