"""Typed JSON-RPC / Event message helpers for the HCIEMU daemon protocol.

This protocol is intentionally language-agnostic (JSON over WebSocket) so the
Python Bumble daemon can later be replaced by a Rust backend without changing
the GPUI frontend.
"""

from __future__ import annotations

from datetime import datetime, timezone
import json
from typing import Any, Dict, Optional


def utc_timestamp() -> str:
    return datetime.now(timezone.utc).strftime("%H:%M:%S.%f")[:-3]


def ok_response(req_id: Any, result: Any = None) -> str:
    return json.dumps(
        {
            "id": req_id,
            "ok": True,
            "result": result,
        },
        default=str,
    )


def error_response(req_id: Any, message: str, code: str = "ERROR") -> str:
    return json.dumps(
        {
            "id": req_id,
            "ok": False,
            "error": {
                "code": code,
                "message": message,
            },
        },
        default=str,
    )


def event_message(event: str, data: Optional[Dict[str, Any]] = None) -> str:
    return json.dumps(
        {
            "event": event,
            "ts": utc_timestamp(),
            "data": data or {},
        },
        default=str,
    )
