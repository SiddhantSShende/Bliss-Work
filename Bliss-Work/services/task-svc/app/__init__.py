"""task-svc.

multiproc.prepare_env() must run before anything imports prometheus_client (no-op unless WEB_CONCURRENCY > 1)."""
from . import multiproc as _multiproc

_multiproc.prepare_env()
