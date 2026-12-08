"""Structured JSON logging to stdout via structlog.

The processor-pipeline setup lives in the shared `shared_logging_setup`
package (services/shared/logging_setup) — identical across every Python
service in this repo. This file supplies only what's specific to auth-svc:
its own logger name.
"""
from __future__ import annotations

import structlog
from shared_logging_setup import configure_logging as _configure_shared_logging

from .log_redaction import install_access_log_redaction

__all__ = ["configure_logging", "log"]


def configure_logging(level: str = "info") -> None:
    """The shared pipeline, plus redaction of single-use secrets in uvicorn's access log
    (see log_redaction.py). main.py imports this name, so it needs no change."""
    _configure_shared_logging(level)
    install_access_log_redaction()


log = structlog.get_logger("auth-svc")
