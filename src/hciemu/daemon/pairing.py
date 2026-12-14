"""Async WebSocket pairing delegate for HCIEMU daemon.

Bridges Bumble SMP pairing callbacks (`accept`, `confirm`, `compare_numbers`,
`get_number`, `display_number`) to the GPUI frontend via JSON-RPC events.
"""

from __future__ import annotations

import asyncio
from typing import Any, Callable, Dict, Optional
import uuid


class DaemonPairingDelegate:
    """Forwards Bumble pairing prompts to connected GUI clients and awaits responses."""

    def __init__(self, emit_event: Callable[[str, Dict[str, Any]], None]):
        self._emit_event = emit_event
        self._pending: Dict[str, asyncio.Future] = {}
        self.delegate_impl = self._build_delegate()

    def _build_delegate(self):
        from bumble.pairing import PairingDelegate as BumblePairingDelegate

        parent = self

        class _Delegate(BumblePairingDelegate):
            async def accept(self) -> bool:
                res = await parent._request(
                    kind="confirm",
                    title="Pairing Request",
                    message="Accept incoming BLE pairing request from peer?",
                    code=None,
                )
                return bool(res.get("accepted", False))

            async def confirm(self, auto: bool = False) -> bool:
                if auto:
                    return True
                res = await parent._request(
                    kind="confirm",
                    title="Confirm Pairing",
                    message="Confirm Just Works pairing with peer?",
                    code=None,
                )
                return bool(res.get("accepted", False))

            async def compare_numbers(self, number: int, digits: int) -> bool:
                code = f"{number:0{digits}d}"
                res = await parent._request(
                    kind="compare",
                    title="Numeric Comparison",
                    message="Verify this 6-digit passkey matches the peer device:",
                    code=code,
                )
                return bool(res.get("accepted", False))

            async def get_number(self) -> Optional[int]:
                res = await parent._request(
                    kind="passkey",
                    title="Enter Passkey",
                    message="Enter the 6-digit passkey displayed on the peer device:",
                    code=None,
                )
                if not res.get("accepted", False):
                    return None
                raw = str(res.get("passkey", "")).strip()
                try:
                    return int(raw)
                except ValueError:
                    return None

            async def display_number(self, number: int, digits: int) -> None:
                code = f"{number:0{digits}d}"
                await parent._request(
                    kind="display",
                    title="Display Passkey",
                    message="Enter this passkey on the peer device:",
                    code=code,
                )

        return _Delegate()

    async def _request(
        self,
        kind: str,
        title: str,
        message: str,
        code: Optional[str],
    ) -> Dict[str, Any]:
        loop = asyncio.get_running_loop()
        req_id = uuid.uuid4().hex[:10]
        fut: asyncio.Future = loop.create_future()
        self._pending[req_id] = fut
        self._emit_event(
            "pairing.request",
            {
                "request_id": req_id,
                "kind": kind,
                "title": title,
                "message": message,
                "code": code,
            },
        )
        try:
            return await asyncio.wait_for(fut, timeout=120.0)
        except asyncio.TimeoutError:
            return {"accepted": False}
        finally:
            self._pending.pop(req_id, None)

    def resolve(self, request_id: str, accepted: bool, passkey: Optional[str] = None) -> bool:
        fut = self._pending.get(request_id)
        if fut is None or fut.done():
            return False
        fut.set_result({"accepted": bool(accepted), "passkey": passkey})
        return True

    def get_delegate(self):
        return self.delegate_impl
