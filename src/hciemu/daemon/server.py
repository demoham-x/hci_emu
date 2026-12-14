#!/usr/bin/env python3
"""WebSocket JSON-RPC daemon wrapping BLETestingApp for the Rust/GPUI workbench.

Run with:
    hciemu-daemon --port 9876 --transport tcp-client:127.0.0.1:9001
"""

from __future__ import annotations

import argparse
import asyncio
import atexit
from collections import deque
import ctypes
import json
import logging
import os
import re
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any, Dict, List, Optional, Set

_ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
_BRIDGE_HDR_RE = re.compile(
    r"^(?P<ts>\d{2}:\d{2}:\d{2}\.\d+)\s+\w+\s+bumble\.bridge:\s+\[(?P<dir>[^\]]+)\]\s+(?P<rest>.+)$"
)

# Ensure UTF-8 stdout/stderr on Windows so Unicode symbols (✓, ✗, etc.) in
# BLETestingApp never raise `UnicodeEncodeError: 'charmap' codec can't encode`.
for _stream in (sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        try:
            _stream.reconfigure(encoding="utf-8", errors="replace")
        except Exception:
            pass

# Support direct execution: `python src/hciemu/daemon/server.py`
if __package__ in (None, ""):
    src_root = Path(__file__).resolve().parents[2]
    if str(src_root) not in sys.path:
        sys.path.insert(0, str(src_root))

from hciemu.app import BLETestingApp
from hciemu.daemon.pairing import DaemonPairingDelegate
from hciemu.daemon.protocol import error_response, event_message, ok_response

logger = logging.getLogger("hciemu.daemon")


class _DaemonLogHandler(logging.Handler):
    """Forwards Python logging records (including Bumble debug logs) to GUI clients."""

    def __init__(self, callback):
        super().__init__()
        self._callback = callback
        self._local = threading.local()

    def emit(self, record: logging.LogRecord) -> None:
        # Never forward websockets transport debug logs (prevents infinite feedback loop)
        if record.name.startswith("websockets"):
            return
        if getattr(self._local, "in_emit", False):
            return
        self._local.in_emit = True
        try:
            msg = self.format(record)
            self._callback(record.levelname, record.name, msg)
        except Exception:
            pass
        finally:
            self._local.in_emit = False


class _StreamTee:
    """Tees stdout/stderr prints to both original stream and GUI Debug Console."""

    def __init__(self, original, level: str, callback):
        self._original = original
        self._level = level
        self._callback = callback
        self._buf = ""
        self._local = threading.local()

    def write(self, text: str) -> int:
        if self._original is not None:
            try:
                self._original.write(text)
            except Exception:
                pass
        if getattr(self._local, "in_write", False) or not text:
            return len(text)
        self._local.in_write = True
        try:
            self._buf += text
            while "\n" in self._buf:
                line, self._buf = self._buf.split("\n", 1)
                stripped = _ANSI_ESCAPE_RE.sub("", line).strip()
                if (
                    stripped
                    and not stripped.startswith("[GATT_PACKET_JSON] ")
                    and "websockets.server" not in stripped
                    and '"event": "debug.log"' not in stripped
                ):
                    self._callback(self._level, "app", stripped)
        except Exception:
            pass
        finally:
            self._local.in_write = False
        return len(text)

    def flush(self) -> None:
        if self._original is not None:
            try:
                self._original.flush()
            except Exception:
                pass

    def __getattr__(self, item):
        return getattr(self._original, item)


class HCIEMUDaemon:
    """Async JSON-RPC WebSocket server exposing all BLETestingApp capabilities."""

    def __init__(self, transport_spec: str = "tcp-client:127.0.0.1:9001"):
        self.transport_spec = transport_spec
        self.clients: Set[Any] = set()
        self.bt_powered: bool = False
        self.connected_peer: Optional[str] = None
        self.bridge_proc: Optional[subprocess.Popen] = None
        self.bridge_source: str = "usb:0"
        self.bridge_target: str = "tcp-server:127.0.0.1:9001"
        self.csv_logging: bool = False
        self.burst_write_active: bool = False
        self.burst_read_active: bool = False
        self.current_mtu: int = 23
        self.gatt_values: Dict[str, Dict[str, Any]] = {}
        self.subscribed_handles: Set[str] = set()
        self._debug_history: deque = deque(maxlen=400)
        self._snoop_history: deque = deque(maxlen=600)
        self._loop: Optional[asyncio.AbstractEventLoop] = None

        # Install stdout/stderr tee and logging handler BEFORE creating BLETestingApp
        # so startup prints, rich.Console output, and all src/ prints are captured.
        self._log_handler = _DaemonLogHandler(self._on_debug_log)
        self._log_handler.setFormatter(logging.Formatter("%(name)s: %(message)s"))
        if not isinstance(sys.stdout, _StreamTee):
            sys.stdout = _StreamTee(sys.stdout, "PRINT", self._on_debug_log)  # type: ignore[assignment]
        if not isinstance(sys.stderr, _StreamTee):
            sys.stderr = _StreamTee(sys.stderr, "STDERR", self._on_debug_log)  # type: ignore[assignment]

        self.app = BLETestingApp(transport_spec)
        self._ensure_log_handler()

        self.pairing_delegate = DaemonPairingDelegate(
            lambda evt, data: self._schedule_broadcast(event_message(evt, data))
        )
        try:
            delegate = self.pairing_delegate.get_delegate()
            io_name = self.app.connector.get_smp_config().get(
                "io_capability", "DISPLAY_OUTPUT_AND_KEYBOARD_INPUT"
            )
            delegate.io_capability = self.app.connector._resolve_io_capability(io_name)
            self.app.connector.set_pairing_delegate(delegate)
        except Exception as exc:
            logger.debug("Pairing delegate setup skipped: %s", exc)

        self.app.set_status_callback(self._on_status_message)
        self.app.set_connection_status_callback(self._on_connection_changed)
        self.app.set_advertising_state_callback(self._on_advertising_changed)

    def _ensure_log_handler(self) -> None:
        # Keep websockets library quiet even when app enables root DEBUG logging
        for ws_name in ("websockets", "websockets.server", "websockets.protocol"):
            ws_log = logging.getLogger(ws_name)
            ws_log.setLevel(logging.WARNING)
            ws_log.propagate = False
        root = logging.getLogger()
        if self._log_handler not in root.handlers:
            root.addHandler(self._log_handler)

    # ── Event broadcasting ────────────────────────────────────────────────────

    def _schedule_broadcast(self, payload: str) -> None:
        if self._loop is None or self._loop.is_closed():
            return
        self._loop.call_soon_threadsafe(
            lambda: asyncio.create_task(self._broadcast(payload))
        )

    async def _broadcast(self, payload: str) -> None:
        if not self.clients:
            return
        stale = []
        for ws in list(self.clients):
            try:
                await ws.send(payload)
            except Exception:
                stale.append(ws)
        for ws in stale:
            self.clients.discard(ws)

    def _attach_snooper_callback(self) -> None:
        snooper = getattr(self.app, "hci_snooper", None)
        if snooper is not None and hasattr(snooper, "set_packet_callback"):
            snooper.set_packet_callback(self._on_hci_packet)

    def _emit_snoop_event(self, data: Dict[str, Any]) -> None:
        payload = event_message("hci.packet", data)
        self._snoop_history.append(payload)
        self._schedule_broadcast(payload)

    def _on_hci_packet(
        self, packet_type: int, data: bytes, direction: str, _timestamp: float
    ) -> None:
        proto_map = {1: "CMD", 2: "ACL", 3: "SCO", 4: "EVT"}
        proto = proto_map.get(int(packet_type), f"0x{int(packet_type):02X}")
        dir_label = "HOST->CONTROLLER" if direction == "host_to_controller" else "CONTROLLER->HOST"
        hex_preview = data[:24].hex(" ").upper()
        if len(data) > 24:
            hex_preview += f" ... ({len(data)}B)"
        self._emit_snoop_event(
            {
                "kind": "header",
                "dir": dir_label,
                "proto": proto,
                "indent": 0,
                "key": "",
                "length": len(data),
                "hex": hex_preview,
                "summary": f"HCI_{proto} len={len(data)} {hex_preview}",
            }
        )

    def _on_debug_log(self, level: str, source: str, message: str) -> None:
        payload = event_message(
            "debug.log",
            {"level": str(level), "source": str(source), "message": str(message)},
        )
        self._debug_history.append(payload)
        self._schedule_broadcast(payload)

    def _pump_bridge_output(self, proc: subprocess.Popen) -> None:
        if proc.stdout is None:
            return
        try:
            for raw_line in proc.stdout:
                clean = _ANSI_ESCAPE_RE.sub("", raw_line).rstrip("\r\n")
                if not clean.strip():
                    continue
                self._on_debug_log("BRIDGE", "hci_bridge", clean.strip())

                m = _BRIDGE_HDR_RE.match(clean.strip())
                if m:
                    rest = m.group("rest").strip()
                    proto = "CMD" if "_COMMAND" in rest else ("EVT" if "_EVENT" in rest else "ACL")
                    self._emit_snoop_event(
                        {
                            "kind": "header",
                            "bridge_ts": m.group("ts"),
                            "dir": m.group("dir"),
                            "proto": proto,
                            "indent": 0,
                            "key": "",
                            "summary": rest,
                        }
                    )
                elif clean.startswith(" ") or clean.startswith("\t"):
                    expanded = clean.replace("\t", "  ")
                    indent = len(expanded) - len(expanded.lstrip(" "))
                    trimmed = expanded.strip()
                    if ":" in trimmed:
                        k, v = trimmed.split(":", 1)
                        key = f"{k.strip()}:"
                        val = v.strip()
                    else:
                        key = ""
                        val = trimmed
                    self._emit_snoop_event(
                        {
                            "kind": "detail",
                            "dir": "",
                            "proto": "",
                            "indent": indent,
                            "key": key,
                            "summary": val,
                        }
                    )
                else:
                    self._emit_snoop_event(
                        {
                            "kind": "status",
                            "dir": "",
                            "proto": "",
                            "indent": 0,
                            "key": "",
                            "summary": clean.strip(),
                        }
                    )
        except Exception:
            pass
        finally:
            rc = proc.poll()
            if rc is not None:
                self._on_status_message(f"Bridge exited (code {rc})")
                self._schedule_broadcast(
                    event_message("state.snapshot", self.build_snapshot())
                )

    def _on_status_message(self, message: str) -> None:
        text = str(message)
        if text.startswith("[GATT_PACKET_JSON] "):
            raw_json = text[len("[GATT_PACKET_JSON] "):]
            try:
                payload = json.loads(raw_json)
                handle_int = int(payload.get("handle", 0))
                handle_hex = f"0x{handle_int:04X}"
                payload["handle_hex"] = handle_hex
                self.gatt_values[handle_hex] = payload
                self._schedule_broadcast(event_message("gatt.packet", payload))
                return
            except Exception:
                pass
        self._schedule_broadcast(
            event_message("status.log", {"level": "INFO", "message": text})
        )

    def _on_connection_changed(self, peer_address: Optional[str]) -> None:
        self.connected_peer = peer_address
        self._schedule_broadcast(
            event_message("connection.changed", {"peer_address": peer_address})
        )
        self._schedule_broadcast(
            event_message("state.snapshot", self.build_snapshot())
        )

    def _on_advertising_changed(self, running: bool) -> None:
        self._schedule_broadcast(
            event_message("advertising.changed", {"running": bool(running)})
        )
        self._schedule_broadcast(
            event_message("state.snapshot", self.build_snapshot())
        )

    # ── State snapshot serialization ──────────────────────────────────────────

    def _serialize_discovered_devices(self) -> List[Dict[str, Any]]:
        devices: List[Dict[str, Any]] = []
        for addr, info in getattr(self.app, "discovered_devices", {}).items():
            if isinstance(info, dict):
                name = info.get("name") or "(unnamed)"
                rssi = info.get("rssi", 0)
                connectable = bool(info.get("connectable", True))
            else:
                name = getattr(info, "name", None) or "(unnamed)"
                rssi = getattr(info, "rssi", 0)
                connectable = bool(getattr(info, "connectable", True))
            devices.append(
                {
                    "address": str(addr),
                    "name": str(name),
                    "rssi": int(rssi) if rssi is not None else 0,
                    "connectable": connectable,
                    "connected": self.connected_peer == str(addr),
                }
            )
        devices.sort(key=lambda d: d["rssi"], reverse=True)
        return devices

    def _serialize_gatt_services(self) -> List[Dict[str, Any]]:
        services_out: List[Dict[str, Any]] = []
        connector = getattr(self.app, "connector", None)
        details = getattr(connector, "service_details", None) if connector else None
        if not details:
            return services_out

        lookup = getattr(self.app, "_lookup_uuid_name", None)

        for svc in details:
            svc_uuid = str(svc.get("uuid") or "")
            svc_name = ""
            if callable(lookup) and svc_uuid:
                try:
                    svc_name = lookup(svc_uuid) or ""
                except Exception:
                    svc_name = ""
            svc_handle = svc.get("handle")
            svc_handle_hex = f"0x{int(svc_handle):04X}" if svc_handle is not None else "0x0000"

            chars_out: List[Dict[str, Any]] = []
            for ch in svc.get("characteristics", []) or []:
                ch_uuid = str(ch.get("uuid") or "")
                ch_name = ""
                if callable(lookup) and ch_uuid:
                    try:
                        ch_name = lookup(ch_uuid) or ""
                    except Exception:
                        ch_name = ""
                raw_props = str(ch.get("properties") or "")
                props = [
                    p.strip()
                    for p in re.split(r"[,|]+", raw_props)
                    if p.strip() and p.strip() != "-"
                ]
                handle_val = ch.get("handle")
                handle_hex = f"0x{int(handle_val):04X}" if handle_val is not None else "0x0000"
                last_val = self.gatt_values.get(handle_hex, {})
                chars_out.append(
                    {
                        "handle": handle_hex,
                        "uuid": ch_uuid,
                        "name": ch_name,
                        "properties": props,
                        "last_hex": str(last_val.get("hex", "")),
                        "last_ascii": str(last_val.get("ascii", "")),
                        "subscribed": handle_hex in self.subscribed_handles,
                    }
                )
            services_out.append(
                {
                    "uuid": svc_uuid,
                    "name": svc_name,
                    "handle": svc_handle_hex,
                    "characteristics": chars_out,
                }
            )
        return services_out

    def _serialize_l2cap_channels(self) -> List[Dict[str, Any]]:
        try:
            return list(self.app.connector.get_open_l2cap_channels())
        except Exception:
            return []

    def _serialize_bonded_devices(self) -> List[Dict[str, Any]]:
        try:
            bonded = self.app.connector.get_bonded_devices() or {}
            if isinstance(bonded, dict):
                return [{"address": str(k), "info": str(v)} for k, v in bonded.items()]
            return [{"address": str(item), "info": ""} for item in bonded]
        except Exception:
            return []

    def _serialize_smp_config(self) -> Dict[str, Any]:
        try:
            cfg = dict(self.app.connector.get_smp_config())
        except Exception:
            cfg = {}
        cfg["auto_restore_cccd_on_reconnect"] = bool(
            getattr(self.app, "auto_restore_cccd_on_reconnect", True)
        )
        return cfg

    def build_snapshot(self) -> Dict[str, Any]:
        bridge_running = (
            self.bridge_proc is not None and self.bridge_proc.poll() is None
        )
        return {
            "transport": self.app.transport_spec,
            "bt_powered": self.bt_powered,
            "connected_peer": self.connected_peer,
            "mtu": self.current_mtu,
            "csv_logging": self.csv_logging,
            "burst_write_active": self.burst_write_active,
            "burst_read_active": self.burst_read_active,
            "advertising": bool(getattr(self.app, "advertising", False)),
            "adv_config": {
                "interval_min_ms": float(getattr(self.app, "adv_interval_min_ms", 100.0)),
                "interval_max_ms": float(getattr(self.app, "adv_interval_max_ms", 120.0)),
                "connectable": bool(getattr(self.app, "adv_connectable", True)),
                "data_hex": str(getattr(self.app, "adv_data_hex", "")),
                "scan_response_hex": str(getattr(self.app, "adv_scan_response_hex", "")),
                "name_enabled": bool(getattr(self.app, "adv_name_enabled", True)),
                "custom_name": getattr(self.app, "adv_custom_name", None) or "",
            },
            "snoop": {
                "enabled": bool(getattr(self.app, "snoop_enabled", False)),
                "ellisys_enabled": bool(getattr(self.app, "snoop_ellisys_enabled", True)),
                "ellisys_host": str(getattr(self.app, "ellisys_host", "127.0.0.1")),
                "ellisys_port": int(getattr(self.app, "ellisys_port", 24352)),
                "ellisys_stream": str(getattr(self.app, "ellisys_stream", "primary")),
                "file_enabled": bool(getattr(self.app, "snoop_file_enabled", True)),
                "btsnoop_filename": str(getattr(self.app, "btsnoop_filename", "")),
                "console_logging": bool(getattr(self.app, "snoop_console_logging", False)),
            },
            "filters": {
                "name": getattr(self.app, "filter_name", None) or "",
                "address": getattr(self.app, "filter_address", None) or "",
            },
            "debug_mode": str(getattr(self.app, "debug_mode", "none")),
            "bridge": {
                "running": bridge_running,
                "source": self.bridge_source,
                "target": self.bridge_target,
                "pid": self.bridge_proc.pid if bridge_running and self.bridge_proc else None,
            },
            "devices": self._serialize_discovered_devices(),
            "gatt_services": self._serialize_gatt_services(),
            "l2cap_channels": self._serialize_l2cap_channels(),
            "bonded_devices": self._serialize_bonded_devices(),
            "smp_config": self._serialize_smp_config(),
        }

    # ── Bridge process helpers ────────────────────────────────────────────────

    def _start_bridge(self, source: str, target: str) -> Dict[str, Any]:
        if self.bridge_proc is not None and self.bridge_proc.poll() is None:
            return {"running": True, "pid": self.bridge_proc.pid, "source": self.bridge_source, "target": self.bridge_target}
        self.bridge_source = source
        self.bridge_target = target
        bridge_exe = Path(sys.executable).resolve().parent / "bumble-hci-bridge.exe"
        if bridge_exe.is_file():
            cmd = [str(bridge_exe), source, target]
        else:
            cmd = [
                sys.executable,
                "-u",
                "-c",
                "import sys; from bumble.apps.hci_bridge import main; sys.argv=['bumble-hci-bridge', *sys.argv[1:]]; main()",
                source,
                target,
            ]
        env = os.environ.copy()
        env["PYTHONUTF8"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        env["PYTHONUNBUFFERED"] = "1"
        creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        self.bridge_proc = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
            env=env,
            creationflags=creationflags,
        )
        threading.Thread(
            target=self._pump_bridge_output,
            args=(self.bridge_proc,),
            daemon=True,
        ).start()
        self._on_status_message(f"Bridge started: {source} -> {target} (PID {self.bridge_proc.pid})")
        return {"running": True, "pid": self.bridge_proc.pid, "source": source, "target": target}

    def _stop_bridge(self) -> Dict[str, Any]:
        if self.bridge_proc is not None and self.bridge_proc.poll() is None:
            self.bridge_proc.terminate()
            try:
                self.bridge_proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.bridge_proc.kill()
        self.bridge_proc = None
        return {"running": False, "pid": None}

    # ── JSON-RPC command dispatcher ───────────────────────────────────────────

    async def dispatch(self, method: str, params: Dict[str, Any]) -> Any:
        p = params or {}

        # State & Health
        if method == "ping":
            return {"pong": True}
        if method == "state.get":
            return self.build_snapshot()

        # Controller & Transport
        if method == "bt.on":
            if p.get("transport"):
                self.app.transport_spec = str(p["transport"])
            await self.app._auto_enable_hci_snoop_on_startup()
            await self.app.app_bluetooth_on()
            self._attach_snooper_callback()
            self.bt_powered = True
            return self.build_snapshot()
        if method == "bt.off":
            await self.app.app_bluetooth_off()
            self.bt_powered = False
            self.connected_peer = None
            return self.build_snapshot()

        if method == "pairing.respond":
            ok = self.pairing_delegate.resolve(
                request_id=str(p.get("request_id", "")),
                accepted=bool(p.get("accepted", False)),
                passkey=p.get("passkey"),
            )
            return {"resolved": ok}

        # Bridge
        if method == "bridge.start":
            res = self._start_bridge(
                str(p.get("source", self.bridge_source)),
                str(p.get("target", self.bridge_target)),
            )
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "bridge.stop":
            res = self._stop_bridge()
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res

        # Filters / Snoop / Debug
        if method == "filters.set":
            await self.app.app_set_filters(
                name_filter=p.get("name") or None,
                address_filter=p.get("address") or None,
                clear=bool(p.get("clear", False)),
            )
            return self.build_snapshot()
        if method == "snoop.toggle":
            await self.app.app_toggle_hci_snoop(
                enable=bool(p.get("enable", not self.app.snoop_enabled)),
                ellisys_host=p.get("ellisys_host"),
                ellisys_port=int(p["ellisys_port"]) if p.get("ellisys_port") is not None else None,
                ellisys_stream=p.get("ellisys_stream"),
                btsnoop_filename=p.get("btsnoop_filename"),
                enable_ellisys=p.get("enable_ellisys"),
                enable_file=p.get("enable_file"),
                enable_console=p.get("enable_console"),
            )
            self._attach_snooper_callback()
            return self.build_snapshot()
        if method == "debug.set":
            await self.app.app_debug_logging(str(p.get("mode", "none")))
            self._ensure_log_handler()
            return self.build_snapshot()

        # Link / Scan / Connect
        if method == "scan.start":
            await self.app.app_scan_devices(
                duration=int(p.get("duration", 10)),
                filter_duplicates=bool(p.get("filter_duplicates", True)),
                active_scan=bool(p.get("active_scan", True)),
            )
            return self.build_snapshot()
        if method == "device.connect":
            await self.app.connect(str(p["address"]))
            return self.build_snapshot()
        if method == "device.disconnect":
            await self.app.app_disconnect()
            return self.build_snapshot()

        # ATT / GATT
        if method == "gatt.discover":
            await self.app.app_discover_services()
            snap = self.build_snapshot()
            await self._broadcast(event_message("state.snapshot", snap))
            return snap
        if method == "gatt.read":
            return await self.app.app_read_characteristic(handle=str(p["handle"]), show_table=False)
        if method == "gatt.write":
            return await self.app.app_write_characteristic(
                handle=str(p["handle"]), hex_value=str(p["hex_value"]), show_table=False
            )
        if method == "gatt.write_no_response":
            return await self.app.app_write_without_response(
                handle=str(p["handle"]), hex_value=str(p["hex_value"]), show_table=False
            )
        if method == "gatt.subscribe":
            h = str(p["handle"])
            res = await self.app.app_subscribe(handle=h, show_table=False)
            self.subscribed_handles.add(h.upper().replace("0X", "0x"))
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "gatt.subscribe_indications":
            h = str(p["handle"])
            res = await self.app.app_subscribe_indications(handle=h, show_table=False)
            self.subscribed_handles.add(h.upper().replace("0X", "0x"))
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "gatt.unsubscribe":
            h = str(p["handle"])
            res = await self.app.app_unsubscribe(handle=h)
            self.subscribed_handles.discard(h.upper().replace("0X", "0x"))
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "gatt.exchange_mtu":
            mtu_req = int(p.get("mtu_size", 247))
            res = await self.app.app_exchange_mtu(mtu_size=mtu_req)
            self.current_mtu = mtu_req
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "gatt.burst_write":
            self.burst_write_active = True
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return await self.app.app_burst_write(
                handle=str(p["handle"]),
                hex_value=str(p["hex_value"]),
                count=int(p.get("count", 0)),
                interval_ms=int(p.get("interval_ms", 100)),
                show_table=False,
            )
        if method == "gatt.burst_write_no_response":
            self.burst_write_active = True
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return await self.app.app_burst_write_without_response(
                handle=str(p["handle"]),
                hex_value=str(p["hex_value"]),
                count=int(p.get("count", 0)),
                interval_ms=int(p.get("interval_ms", 100)),
                show_table=False,
            )
        if method == "gatt.stop_burst_write":
            self.burst_write_active = False
            res = await self.app.app_stop_burst_write()
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "gatt.burst_read":
            self.burst_read_active = True
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return await self.app.app_burst_read(
                handle=str(p["handle"]),
                count=int(p.get("count", 0)),
                interval_ms=int(p.get("interval_ms", 100)),
                print_each_read=bool(p.get("print_each_read", False)),
                show_table=False,
            )
        if method == "gatt.stop_burst_read":
            self.burst_read_active = False
            res = await self.app.app_stop_burst_read()
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "csv.start":
            res = await self.app.app_start_csv_logging(filename=p.get("filename") or None)
            self.csv_logging = True
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res
        if method == "csv.stop":
            res = await self.app.app_stop_csv_logging()
            self.csv_logging = False
            await self._broadcast(event_message("state.snapshot", self.build_snapshot()))
            return res

        # SMP / Security
        if method == "smp.pair":
            await self.app.app_pair()
            return self.build_snapshot()
        if method == "smp.security_request":
            await self.app.app_send_security_request()
            return self.build_snapshot()
        if method == "smp.unpair":
            await self.app.app_unpair(index=int(p["index"]), show_bonded_devices=False)
            return self.build_snapshot()
        if method == "smp.update_config":
            if "io_capability" in p:
                await self.app.app_smp_io_capability(str(p["io_capability"]))
            if "mitm_required" in p:
                await self.app.app_smp_mitm_required(bool(p["mitm_required"]))
            if "le_secure_connections" in p:
                await self.app.app_smp_secure_connections(bool(p["le_secure_connections"]))
            if "bonding_enabled" in p:
                await self.app.app_smp_bonding(bool(p["bonding_enabled"]))
            if "auto_pair_encrypt" in p:
                await self.app.app_smp_auto_pair_encrypt(bool(p["auto_pair_encrypt"]))
            if "auto_encrypt_if_bonded" in p:
                await self.app.app_smp_auto_encrypt_if_bonded(bool(p["auto_encrypt_if_bonded"]))
            if "auto_restore_cccd" in p:
                await self.app.app_auto_restore_cccd_on_reconnect(bool(p["auto_restore_cccd"]))
            if "min_enc_key_size" in p or "max_enc_key_size" in p:
                await self.app.app_smp_encryption_key_size(
                    min_size=int(p.get("min_enc_key_size", 7)),
                    max_size=int(p.get("max_enc_key_size", 16)),
                )
            return self.build_snapshot()

        # Advertising
        if method == "adv.set_params":
            await self.app.app_set_advertising_parameters(
                interval_min_ms=float(p.get("interval_min_ms", 100.0)),
                interval_max_ms=float(p.get("interval_max_ms", 120.0)),
                connectable=bool(p.get("connectable", True)),
            )
            return self.build_snapshot()
        if method == "adv.set_data":
            await self.app.app_set_advertising_data(
                adv_data_hex=str(p.get("adv_data_hex", "")),
                scan_response_hex=str(p.get("scan_response_hex", "")),
            )
            return self.build_snapshot()
        if method == "adv.set_name":
            await self.app.app_set_advertising_name(
                enabled=bool(p.get("enabled", True)),
                name=p.get("name") or None,
            )
            return self.build_snapshot()
        if method == "adv.start":
            await self.app.app_start_advertising()
            return self.build_snapshot()
        if method == "adv.stop":
            await self.app.app_stop_advertising()
            return self.build_snapshot()

        # L2CAP (CBFC / ECBFC)
        if method == "l2cap.start_server":
            await self.app.app_l2cap_start_cbfc_server(
                psm=int(p.get("psm", 0x0080)),
                mtu=int(p.get("mtu", 2048)),
                mps=int(p.get("mps", 2048)),
                max_credits=int(p.get("max_credits", 256)),
            )
            return self.build_snapshot()
        if method == "l2cap.stop_server":
            await self.app.app_l2cap_stop_cbfc_server(psm=int(p["psm"]))
            return self.build_snapshot()
        if method == "l2cap.create_cbfc":
            await self.app.app_l2cap_create_cbfc(
                psm=int(p.get("psm", 0x0080)),
                mtu=int(p.get("mtu", 2048)),
                mps=int(p.get("mps", 2048)),
                max_credits=int(p.get("max_credits", 256)),
            )
            return self.build_snapshot()
        if method == "l2cap.create_ecbfc":
            await self.app.app_l2cap_create_ecbfc(
                psm=int(p.get("psm", 0x0080)),
                count=int(p.get("count", 2)),
                mtu=int(p.get("mtu", 2048)),
                mps=int(p.get("mps", 2048)),
                max_credits=int(p.get("max_credits", 256)),
            )
            return self.build_snapshot()
        if method == "l2cap.send_data":
            await self.app.app_l2cap_send_data(
                source_cid=int(p["source_cid"]),
                hex_data=str(p["hex_data"]),
                wait_drain=bool(p.get("wait_drain", True)),
            )
            return self.build_snapshot()
        if method == "l2cap.send_credits":
            await self.app.app_l2cap_send_credits(
                source_cid=int(p["source_cid"]),
                credits=int(p.get("credits", 1)),
            )
            return self.build_snapshot()
        if method == "l2cap.disconnect":
            await self.app.app_l2cap_disconnect_channel(source_cid=int(p["source_cid"]))
            return self.build_snapshot()
        if method == "l2cap.reconfigure_ecbfc":
            await self.app.app_l2cap_reconfigure_ecbfc(
                source_cids=[int(c) for c in p["source_cids"]],
                mtu=int(p.get("mtu", 2048)),
                mps=int(p.get("mps", 2048)),
            )
            return self.build_snapshot()

        # Apple Services (ANCS / AMS)
        if method == "apple.initialize":
            await self.app.app_apple_initialize(
                discover_if_needed=bool(p.get("discover_if_needed", True))
            )
            return self.build_snapshot()
        if method == "apple.subscribe_ancs":
            await self.app.app_apple_subscribe_ancs(
                auto_fetch_details=bool(p.get("auto_fetch_details", True)),
                auto_fetch_app_attributes=bool(p.get("auto_fetch_app_attributes", True)),
            )
            return self.build_snapshot()
        if method == "apple.ancs_notification_attrs":
            return await self.app.app_apple_request_ancs_notification_attributes(
                str(p["notification_uid"])
            )
        if method == "apple.ancs_app_attrs":
            return await self.app.app_apple_request_ancs_app_attributes(
                str(p["app_identifier"])
            )
        if method == "apple.ancs_action":
            return await self.app.app_apple_perform_ancs_action(
                str(p["notification_uid"]), str(p["action"])
            )
        if method == "apple.subscribe_ams":
            await self.app.app_apple_subscribe_ams(
                register_defaults=bool(p.get("register_defaults", True)),
                auto_read_truncated=bool(p.get("auto_read_truncated", True)),
            )
            return self.build_snapshot()
        if method == "apple.ams_register_updates":
            return await self.app.app_apple_register_ams_updates(
                str(p["entity"]), list(p["attributes"])
            )
        if method == "apple.ams_read_attr":
            return await self.app.app_apple_read_ams_attribute(
                str(p["entity"]), str(p["attribute"])
            )
        if method == "apple.ams_command":
            return await self.app.app_apple_send_ams_command(str(p["command"]))

        raise ValueError(f"Unknown RPC method: {method}")

    # ── WebSocket connection handler ──────────────────────────────────────────

    async def handle_client(self, websocket: Any) -> None:
        self.clients.add(websocket)
        try:
            await websocket.send(event_message("state.snapshot", self.build_snapshot()))
            for cached_snoop in list(self._snoop_history):
                await websocket.send(cached_snoop)
            for cached_log in list(self._debug_history):
                await websocket.send(cached_log)
            async for raw in websocket:
                req_id = None
                try:
                    msg = json.loads(raw)
                    req_id = msg.get("id")
                    method = msg.get("method")
                    params = msg.get("params") or {}
                    if not isinstance(method, str):
                        await websocket.send(error_response(req_id, "Missing method", "INVALID_REQUEST"))
                        continue
                    result = await self.dispatch(method, params)
                    await websocket.send(ok_response(req_id, result))
                except Exception as exc:
                    logger.exception("RPC error: %s", exc)
                    await websocket.send(error_response(req_id, str(exc)))
        finally:
            self.clients.discard(websocket)

    async def serve(
        self,
        host: str = "127.0.0.1",
        port: int = 9876,
        parent_pid: Optional[int] = None,
    ) -> None:
        try:
            import websockets
        except ImportError as exc:
            raise RuntimeError(
                "GUI daemon requires optional dependency 'websockets'. "
                "Install with: pip install HCIEMU[gui]"
            ) from exc

        self._loop = asyncio.get_running_loop()
        atexit.register(self._stop_bridge)
        logger.info("HCIEMU daemon listening on ws://%s:%d", host, port)

        stop_event = asyncio.Event()
        watchdog_task = None
        if parent_pid is not None and parent_pid > 0:
            watchdog_task = asyncio.create_task(
                self._watch_parent(parent_pid, stop_event)
            )

        try:
            async with websockets.serve(self.handle_client, host, port):
                await stop_event.wait()
        finally:
            if watchdog_task is not None:
                watchdog_task.cancel()
            self._stop_bridge()
            try:
                await self.app.app_bluetooth_off()
            except Exception:
                pass

    @staticmethod
    def _is_pid_alive(pid: int) -> bool:
        if sys.platform == "win32":
            PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
            STILL_ACTIVE = 259
            kernel32 = ctypes.windll.kernel32
            handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(pid))
            if not handle:
                return False
            try:
                code = ctypes.c_ulong()
                if kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
                    return code.value == STILL_ACTIVE
                return False
            finally:
                kernel32.CloseHandle(handle)
        try:
            os.kill(pid, 0)
            return True
        except OSError:
            return False

    async def _watch_parent(self, parent_pid: int, stop_event: asyncio.Event) -> None:
        while not stop_event.is_set():
            await asyncio.sleep(1.0)
            if not self._is_pid_alive(parent_pid):
                logger.info("Parent GUI process %d exited; shutting down daemon + bridge.", parent_pid)
                self._stop_bridge()
                stop_event.set()
                return


def run_daemon_cli() -> None:
    parser = argparse.ArgumentParser(description="HCIEMU WebSocket JSON-RPC Daemon")
    parser.add_argument("--host", default="127.0.0.1", help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=9876, help="Bind port (default: 9876)")
    parser.add_argument(
        "--transport",
        default="tcp-client:127.0.0.1:9001",
        help="Bumble HCI transport spec",
    )
    parser.add_argument(
        "--parent-pid",
        type=int,
        default=None,
        help="Optional parent GUI PID; daemon auto-exits when parent terminates",
    )
    parser.add_argument("-v", "--verbose", action="store_true", help="Verbose logging")
    args = parser.parse_args()

    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
    )

    daemon = HCIEMUDaemon(transport_spec=args.transport)
    try:
        asyncio.run(
            daemon.serve(
                host=args.host,
                port=args.port,
                parent_pid=args.parent_pid,
            )
        )
    except KeyboardInterrupt:
        daemon._stop_bridge()


if __name__ == "__main__":
    run_daemon_cli()
