//! Language-agnostic JSON-RPC WebSocket client for HCIEMU daemon.
//!
//! Connects to `ws://127.0.0.1:9876` (Python Bumble daemon today; swappable
//! to a native Rust BLE backend later with zero UI changes).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;
use tungstenite::{connect, Message};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BleDevice {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rssi: i32,
    #[serde(default)]
    pub connectable: bool,
    #[serde(default)]
    pub connected: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GattCharacteristic {
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub properties: Vec<String>,
    #[serde(default)]
    pub last_hex: String,
    #[serde(default)]
    pub last_ascii: String,
    #[serde(default)]
    pub subscribed: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct GattService {
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub characteristics: Vec<GattCharacteristic>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct L2capChannel {
    #[serde(default)]
    pub source_cid: i64,
    #[serde(default)]
    pub psm: Value,
    #[serde(default)]
    pub mtu: i64,
    #[serde(default)]
    pub peer_mtu: i64,
    #[serde(default)]
    pub credits_ours: i64,
    #[serde(default)]
    pub credits_peer: i64,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BondedDevice {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub info: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BridgeState {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub target: String,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SnoopState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub ellisys_enabled: bool,
    #[serde(default)]
    pub ellisys_host: String,
    #[serde(default)]
    pub ellisys_port: u16,
    #[serde(default)]
    pub ellisys_stream: String,
    #[serde(default)]
    pub file_enabled: bool,
    #[serde(default)]
    pub btsnoop_filename: String,
    #[serde(default)]
    pub console_logging: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AdvConfig {
    #[serde(default)]
    pub interval_min_ms: f64,
    #[serde(default)]
    pub interval_max_ms: f64,
    #[serde(default)]
    pub connectable: bool,
    #[serde(default)]
    pub data_hex: String,
    #[serde(default)]
    pub scan_response_hex: String,
    #[serde(default)]
    pub name_enabled: bool,
    #[serde(default)]
    pub custom_name: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct FilterState {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DaemonSnapshot {
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub bt_powered: bool,
    pub connected_peer: Option<String>,
    #[serde(default)]
    pub mtu: u16,
    #[serde(default)]
    pub csv_logging: bool,
    #[serde(default)]
    pub burst_write_active: bool,
    #[serde(default)]
    pub burst_read_active: bool,
    #[serde(default)]
    pub advertising: bool,
    #[serde(default)]
    pub adv_config: AdvConfig,
    #[serde(default)]
    pub snoop: SnoopState,
    #[serde(default)]
    pub filters: FilterState,
    #[serde(default)]
    pub debug_mode: String,
    #[serde(default)]
    pub bridge: BridgeState,
    #[serde(default)]
    pub devices: Vec<BleDevice>,
    #[serde(default)]
    pub gatt_services: Vec<GattService>,
    #[serde(default)]
    pub l2cap_channels: Vec<L2capChannel>,
    #[serde(default)]
    pub bonded_devices: Vec<BondedDevice>,
    #[serde(default)]
    pub smp_config: Value,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub ts: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct DebugLogEntry {
    pub ts: String,
    pub level: String,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct HciPacketEntry {
    pub ts: String,
    pub kind: String,
    pub dir: String,
    pub proto: String,
    pub indent: usize,
    pub key: String,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct NotificationEntry {
    pub ts: String,
    pub handle: String,
    pub description: String,
    pub hex: String,
    pub ascii: String,
    pub event_type: String,
}

#[derive(Debug, Clone)]
pub struct PairingPrompt {
    pub request_id: String,
    pub kind: String,
    pub title: String,
    pub message: String,
    pub code: Option<String>,
}

#[derive(Debug, Default)]
pub struct SharedState {
    pub daemon_connected: bool,
    pub connect_attempts: u32,
    pub connect_status: String,
    pub daemon_steps: VecDeque<String>,
    pub snapshot: DaemonSnapshot,
    pub logs: VecDeque<LogEntry>,
    pub debug_logs: VecDeque<DebugLogEntry>,
    pub snoop_packets: VecDeque<HciPacketEntry>,
    pub notifications: VecDeque<NotificationEntry>,
    pub pairing_prompt: Option<PairingPrompt>,
    pub version: u64,
}

impl SharedState {
    pub fn push_daemon_step(&mut self, msg: String) {
        self.connect_status = msg.clone();
        self.daemon_steps.push_back(msg);
        while self.daemon_steps.len() > 25 {
            self.daemon_steps.pop_front();
        }
        self.version += 1;
    }
    pub fn push_log(&mut self, ts: String, level: String, message: String) {
        self.logs.push_back(LogEntry { ts, level, message });
        while self.logs.len() > 600 {
            self.logs.pop_front();
        }
        self.version += 1;
    }

    pub fn push_debug_log(&mut self, ts: String, level: String, source: String, message: String) {
        self.debug_logs.push_back(DebugLogEntry {
            ts,
            level,
            source,
            message,
        });
        while self.debug_logs.len() > 1000 {
            self.debug_logs.pop_front();
        }
        self.version += 1;
    }

    pub fn push_snoop(&mut self, entry: HciPacketEntry) {
        // Chronological order (top-to-bottom) so multi-line HCI events read like BRIDGE.bat
        self.snoop_packets.push_back(entry);
        while self.snoop_packets.len() > 800 {
            self.snoop_packets.pop_front();
        }
        self.version += 1;
    }

    pub fn push_notification(&mut self, entry: NotificationEntry) {
        self.notifications.push_back(entry);
        while self.notifications.len() > 600 {
            self.notifications.pop_front();
        }
        self.version += 1;
    }
}

pub struct RpcClient {
    pub state: Arc<Mutex<SharedState>>,
    tx: mpsc::Sender<String>,
    next_id: AtomicU64,
}

impl RpcClient {
    pub fn spawn(url: String) -> Arc<Self> {
        let state = Arc::new(Mutex::new(SharedState {
            connect_status: format!("Waiting for daemon at {url}..."),
            ..Default::default()
        }));
        let (tx, rx) = mpsc::channel::<String>();

        let state_bg = Arc::clone(&state);
        thread::spawn(move || {
            let mut pending_out: VecDeque<String> = VecDeque::new();
            loop {
                {
                    let mut st = state_bg.lock().unwrap();
                    st.connect_attempts += 1;
                    st.connect_status = format!(
                        "Connecting to {url} (attempt #{})...",
                        st.connect_attempts
                    );
                    st.version += 1;
                }
                match connect(&url) {
                    Ok((mut socket, _)) => {
                        if let tungstenite::stream::MaybeTlsStream::Plain(ref tcp) = socket.get_ref() {
                            let _ = tcp.set_read_timeout(Some(Duration::from_millis(35)));
                        }
                        {
                            let mut st = state_bg.lock().unwrap();
                            st.daemon_connected = true;
                            st.connect_attempts = 0;
                            st.connect_status = format!("Connected to {url}");
                            st.push_log(
                                "local".into(),
                                "OK".into(),
                                format!("Connected to HCIEMU daemon at {url}"),
                            );
                        }

                        loop {
                            while let Ok(msg) = rx.try_recv() {
                                pending_out.push_back(msg);
                            }
                            while let Some(msg) = pending_out.pop_front() {
                                if socket.send(Message::Text(msg.into())).is_err() {
                                    break;
                                }
                            }

                            match socket.read() {
                                Ok(Message::Text(text)) => {
                                    Self::handle_incoming(&state_bg, text.as_str());
                                }
                                Ok(Message::Close(_)) => break,
                                Ok(_) => {}
                                Err(tungstenite::Error::Io(ref e))
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                                Err(_) => break,
                            }
                        }

                        {
                            let mut st = state_bg.lock().unwrap();
                            st.daemon_connected = false;
                            st.push_log(
                                "local".into(),
                                "WARN".into(),
                                "Disconnected from daemon — reconnecting...".into(),
                            );
                        }
                    }
                    Err(err) => {
                        {
                            let mut st = state_bg.lock().unwrap();
                            st.connect_status = format!(
                                "Waiting for daemon on {url} (attempt #{}: {})",
                                st.connect_attempts, err
                            );
                            st.version += 1;
                        }
                        while let Ok(msg) = rx.try_recv() {
                            if pending_out.len() < 32 {
                                pending_out.push_back(msg);
                            }
                        }
                    }
                }
                thread::sleep(Duration::from_millis(750));
            }
        });

        Arc::new(Self {
            state,
            tx,
            next_id: AtomicU64::new(1),
        })
    }

    fn handle_incoming(state: &Arc<Mutex<SharedState>>, raw: &str) {
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
            return;
        };

        let mut st = state.lock().unwrap();
        if let Some(event) = val.get("event").and_then(|v| v.as_str()) {
            let ts = val
                .get("ts")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let data = val.get("data").cloned().unwrap_or(Value::Null);
            match event {
                "state.snapshot" => {
                    if let Ok(snap) = serde_json::from_value::<DaemonSnapshot>(data) {
                        st.snapshot = snap;
                        st.version += 1;
                    }
                }
                "status.log" => {
                    let level = data
                        .get("level")
                        .and_then(|v| v.as_str())
                        .unwrap_or("INFO")
                        .to_string();
                    let msg = data
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    st.push_log(ts, level, msg);
                }
                "debug.log" => {
                    let level = data
                        .get("level")
                        .and_then(|v| v.as_str())
                        .unwrap_or("DEBUG")
                        .to_string();
                    let source = data
                        .get("source")
                        .and_then(|v| v.as_str())
                        .unwrap_or("python")
                        .to_string();
                    let msg = data
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    st.push_debug_log(ts, level, source, msg);
                }
                "hci.packet" => {
                    let display_ts = data
                        .get("bridge_ts")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&ts)
                        .to_string();
                    st.push_snoop(HciPacketEntry {
                        ts: display_ts,
                        kind: data.get("kind").and_then(|v| v.as_str()).unwrap_or("header").to_string(),
                        dir: data.get("dir").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        proto: data.get("proto").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        indent: data.get("indent").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                        key: data.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        summary: data.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    });
                }
                "gatt.packet" => {
                    let handle = data
                        .get("handle_hex")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0x0000")
                        .to_string();
                    let hex = data.get("hex").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let ascii = data.get("ascii").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let desc = data
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let event_type = data
                        .get("event_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("notify")
                        .to_string();

                    // Update cached last value in GATT tree too
                    for svc in &mut st.snapshot.gatt_services {
                        for ch in &mut svc.characteristics {
                            if ch.handle.eq_ignore_ascii_case(&handle) {
                                ch.last_hex = hex.clone();
                                ch.last_ascii = ascii.clone();
                            }
                        }
                    }

                    st.push_notification(NotificationEntry {
                        ts,
                        handle,
                        description: desc,
                        hex,
                        ascii,
                        event_type,
                    });
                }
                "pairing.request" => {
                    st.pairing_prompt = Some(PairingPrompt {
                        request_id: data.get("request_id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        kind: data.get("kind").and_then(|v| v.as_str()).unwrap_or("confirm").to_string(),
                        title: data.get("title").and_then(|v| v.as_str()).unwrap_or("Pairing").to_string(),
                        message: data.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        code: data.get("code").and_then(|v| v.as_str()).map(|s| s.to_string()),
                    });
                    st.version += 1;
                }
                _ => {
                    st.push_log(ts, "EVT".into(), format!("{event}: {data}"));
                }
            }
            return;
        }

        let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if ok {
            if let Some(result) = val.get("result") {
                if let Ok(snap) = serde_json::from_value::<DaemonSnapshot>(result.clone()) {
                    if !snap.transport.is_empty() || snap.bt_powered {
                        st.snapshot = snap;
                        st.version += 1;
                    }
                }
            }
        } else if let Some(err) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
        {
            st.push_log("rpc".into(), "ERR".into(), err.to_string());
        }
    }

    pub fn call(&self, method: &str, params: Value) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let _ = self.tx.send(payload.to_string());
    }

    pub fn clear_logs(&self) {
        let mut st = self.state.lock().unwrap();
        st.logs.clear();
        st.version += 1;
    }

    pub fn clear_debug_logs(&self) {
        let mut st = self.state.lock().unwrap();
        st.debug_logs.clear();
        st.version += 1;
    }

    pub fn clear_snoop(&self) {
        let mut st = self.state.lock().unwrap();
        st.snoop_packets.clear();
        st.version += 1;
    }

    pub fn clear_notifications(&self) {
        let mut st = self.state.lock().unwrap();
        st.notifications.clear();
        st.version += 1;
    }

    pub fn dismiss_pairing(&self) {
        let mut st = self.state.lock().unwrap();
        st.pairing_prompt = None;
        st.version += 1;
    }
}
