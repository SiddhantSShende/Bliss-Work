"""TEST TOOL (outbox-chaos.py, CHAOS_PROXY=1): TCP proxy in front of the Kafka broker, to inject NETWORK-LEVEL acknowledgement loss.
Clients connect here (this container carries the broker's advertised name); bytes are forwarded to the real broker. While the file
/tmp/drop exists, client->broker bytes are still forwarded (the broker receives and WRITES the produce request) but broker->client
bytes are silently discarded: the client never sees the acknowledgement."""
import asyncio
import os

UPSTREAM = (os.environ.get("UPSTREAM_HOST", "kafka-real"), 9092)


async def pipe(r, w, drop_check):
    try:
        while True:
            data = await r.read(65536)
            if not data:
                break
            if drop_check and os.path.exists("/tmp/drop"):
                continue
            w.write(data)
            await w.drain()
    except Exception:
        pass
    finally:
        try:
            w.close()
        except Exception:
            pass


async def handle(cr, cw):
    try:
        ur, uw = await asyncio.open_connection(*UPSTREAM)
    except Exception:
        cw.close()
        return
    await asyncio.gather(pipe(cr, uw, False), pipe(ur, cw, True))


async def main():
    srv = await asyncio.start_server(handle, "0.0.0.0", 9092)
    print("proxy up", flush=True)
    async with srv:
        await srv.serve_forever()

asyncio.run(main())
