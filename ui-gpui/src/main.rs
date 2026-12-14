//! HCIEMU RSCode-style Workbench (Rust + GPUI).
//!
//! Full-featured native DirectX 11 desktop workbench for Bumble BLE testing:
//! - Auto-spawns the Python WebSocket JSON-RPC daemon (swappable to Rust later)
//! - Activity Bar + Context Sidebar + Tabbed 7-module Editor + 3-Tab Bottom Panel + Status Bar
//! - Keyboard `Ctrl+K` Command Palette + Interactive SMP Pairing Modal
//! - Real text inputs for GATT, Burst, L2CAP, Apple ANCS/AMS, Advertiser, Bridge & Snoop

mod daemon_proc;
mod input;
mod popout;
mod rpc;
mod theme;

use daemon_proc::ManagedDaemon;
use gpui::*;
use input::TextInput;
use popout::{
    compute_thumb, format_debug_line, format_notif_line, format_output_line, format_snoop_line,
    render_debug_row, render_notif_row, render_output_row, render_snoop_row, PopoutKind,
    PopoutPanelWindow,
};
use rpc::{
    DaemonSnapshot, DebugLogEntry, HciPacketEntry, LogEntry, NotificationEntry, PairingPrompt,
    RpcClient,
};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavView {
    Scan,
    Gatt,
    Security,
    L2cap,
    Apple,
    Advertiser,
    Bridge,
}

impl NavView {
    const ALL: [NavView; 7] = [
        NavView::Scan,
        NavView::Gatt,
        NavView::Security,
        NavView::L2cap,
        NavView::Apple,
        NavView::Advertiser,
        NavView::Bridge,
    ];

    fn code(self) -> &'static str {
        match self {
            NavView::Scan => "SC",
            NavView::Gatt => "GT",
            NavView::Security => "SM",
            NavView::L2cap => "L2",
            NavView::Apple => "AP",
            NavView::Advertiser => "AD",
            NavView::Bridge => "SN",
        }
    }

    fn title(self) -> &'static str {
        match self {
            NavView::Scan => "Scanner & Link",
            NavView::Gatt => "GATT Explorer",
            NavView::Security => "Security & SMP",
            NavView::L2cap => "L2CAP",
            NavView::Apple => "ANCS / AMS",
            NavView::Advertiser => "Advertiser",
            NavView::Bridge => "HCI Snoop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelTab {
    Snoop,
    Notifications,
    DebugConsole,
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    SidebarWidth,
    PanelHeight,
    PanelScrollbar,
}

#[derive(Clone, Copy)]
struct PaletteCommand {
    id: &'static str,
    label: &'static str,
    category: &'static str,
}

const PALETTE_COMMANDS: &[PaletteCommand] = &[
    PaletteCommand { id: "bt.on", label: "Bluetooth: Power ON", category: "Controller" },
    PaletteCommand { id: "bt.off", label: "Bluetooth: Power OFF", category: "Controller" },
    PaletteCommand { id: "scan.start", label: "Link: Start BLE Scan", category: "Scanner" },
    PaletteCommand { id: "device.disconnect", label: "Link: Disconnect Active Peer", category: "Scanner" },
    PaletteCommand { id: "gatt.discover", label: "GATT: Discover Services", category: "ATT/GATT" },
    PaletteCommand { id: "gatt.mtu", label: "GATT: Exchange ATT MTU (247)", category: "ATT/GATT" },
    PaletteCommand { id: "gatt.stop_burst", label: "GATT: Stop All Burst Operations", category: "ATT/GATT" },
    PaletteCommand { id: "csv.toggle", label: "GATT: Toggle CSV Notification Logging", category: "ATT/GATT" },
    PaletteCommand { id: "smp.pair", label: "SMP: Pair / Encrypt Connection", category: "Security" },
    PaletteCommand { id: "smp.secreq", label: "SMP: Send Security Request", category: "Security" },
    PaletteCommand { id: "l2cap.server", label: "L2CAP: Start CBFC Server", category: "L2CAP" },
    PaletteCommand { id: "l2cap.ecbfc", label: "L2CAP: Create ECBFC Channel Set", category: "L2CAP" },
    PaletteCommand { id: "apple.init", label: "Apple: Initialize ANCS & AMS", category: "Apple" },
    PaletteCommand { id: "apple.ancs", label: "Apple: Subscribe ANCS Notifications", category: "Apple" },
    PaletteCommand { id: "apple.ams", label: "Apple: Subscribe AMS Media Updates", category: "Apple" },
    PaletteCommand { id: "adv.toggle", label: "Advertiser: Start / Stop Advertising", category: "Advertiser" },
    PaletteCommand { id: "bridge.toggle", label: "Bridge: Start / Stop HCI Bridge", category: "Bridge" },
    PaletteCommand { id: "snoop.toggle", label: "Capture: Toggle HCI Snoop (Ellisys + BTSnoop)", category: "Bridge" },
];

const IO_CAPABILITIES: &[&str] = &[
    "DISPLAY_OUTPUT_AND_KEYBOARD_INPUT",
    "KEYBOARD_ONLY",
    "DISPLAY_ONLY",
    "NO_INPUT_NO_OUTPUT",
    "KEYBOARD_DISPLAY",
];

fn parse_int(raw: &str, default: i64) -> i64 {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).unwrap_or(default)
    } else {
        s.parse::<i64>().unwrap_or(default)
    }
}

struct HciemuWorkbench {
    daemon: Arc<ManagedDaemon>,
    daemon_port: u16,
    rpc: Arc<RpcClient>,
    focus_handle: FocusHandle,
    view: NavView,
    sidebar_open: bool,
    sidebar_width: f32,
    panel_open: bool,
    panel_height: f32,
    panel_maximized: bool,
    panel_tab: PanelTab,
    panel_scroll: ScrollHandle,
    panel_follow_live: bool,
    dragging: Option<DragTarget>,
    palette_open: bool,
    last_seen_version: u64,

    // Local UI toggles
    scan_active: bool,
    scan_filter_dups: bool,
    adv_connectable: bool,
    adv_name_enabled: bool,
    io_cap_index: usize,

    // Interactive TextInputs
    in_palette: Entity<TextInput>,
    in_pairing_passkey: Entity<TextInput>,

    in_filter_name: Entity<TextInput>,
    in_filter_addr: Entity<TextInput>,
    in_scan_duration: Entity<TextInput>,
    in_manual_addr: Entity<TextInput>,

    in_gatt_handle: Entity<TextInput>,
    in_gatt_write_hex: Entity<TextInput>,
    in_gatt_mtu: Entity<TextInput>,
    in_burst_count: Entity<TextInput>,
    in_burst_interval: Entity<TextInput>,

    in_l2cap_psm: Entity<TextInput>,
    in_l2cap_count: Entity<TextInput>,
    in_l2cap_mtu: Entity<TextInput>,
    in_l2cap_mps: Entity<TextInput>,
    in_l2cap_credits: Entity<TextInput>,
    in_l2cap_data_hex: Entity<TextInput>,

    in_ancs_uid: Entity<TextInput>,
    in_ancs_app_id: Entity<TextInput>,

    in_adv_name: Entity<TextInput>,
    in_adv_min: Entity<TextInput>,
    in_adv_max: Entity<TextInput>,
    in_adv_data_hex: Entity<TextInput>,
    in_adv_scan_rsp_hex: Entity<TextInput>,

    in_bridge_src: Entity<TextInput>,
    in_bridge_dst: Entity<TextInput>,
    in_ellisys_host: Entity<TextInput>,
    in_ellisys_port: Entity<TextInput>,
    in_btsnoop_file: Entity<TextInput>,
}

impl HciemuWorkbench {
    fn new_with_view(
        daemon: Arc<ManagedDaemon>,
        daemon_port: u16,
        rpc: Arc<RpcClient>,
        initial_view: NavView,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let should_quit = this
                .update(cx, |view, cx| {
                    let ver = view.rpc.state.lock().unwrap().version;
                    if ver != view.last_seen_version {
                        view.last_seen_version = ver;
                        if view.panel_follow_live {
                            view.panel_scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }
                })
                .is_err();
            if should_quit {
                break;
            }
        })
        .detach();

        Self {
            daemon,
            daemon_port,
            rpc,
            focus_handle: cx.focus_handle(),
            view: initial_view,
            sidebar_open: true,
            sidebar_width: 270.0,
            panel_open: true,
            panel_height: 210.0,
            panel_maximized: false,
            panel_tab: PanelTab::Snoop,
            panel_scroll: ScrollHandle::new(),
            panel_follow_live: true,
            dragging: None,
            palette_open: false,
            last_seen_version: 0,

            scan_active: true,
            scan_filter_dups: true,
            adv_connectable: true,
            adv_name_enabled: true,
            io_cap_index: 0,

            in_palette: cx.new(|cx| TextInput::new("Type a BLE command (scan, mtu, burst, l2cap, ancs, pair, snoop)...", "", cx)),
            in_pairing_passkey: cx.new(|cx| TextInput::new("Enter 6-digit passkey (e.g. 123456)", "", cx)),

            in_filter_name: cx.new(|cx| TextInput::new("Name filter...", "", cx)),
            in_filter_addr: cx.new(|cx| TextInput::new("BD_ADDR prefix...", "", cx)),
            in_scan_duration: cx.new(|cx| TextInput::new("Seconds", "10", cx)),
            in_manual_addr: cx.new(|cx| TextInput::new("AA:BB:CC:DD:EE:FF", "", cx)),

            in_gatt_handle: cx.new(|cx| TextInput::new("0x0016", "0x0016", cx)),
            in_gatt_write_hex: cx.new(|cx| TextInput::new("Hex bytes (e.g. DE AD BE EF)", "DE AD BE EF", cx)),
            in_gatt_mtu: cx.new(|cx| TextInput::new("23-517", "247", cx)),
            in_burst_count: cx.new(|cx| TextInput::new("0 = infinite", "100", cx)),
            in_burst_interval: cx.new(|cx| TextInput::new("ms", "50", cx)),

            in_l2cap_psm: cx.new(|cx| TextInput::new("0x0080", "0x0080", cx)),
            in_l2cap_count: cx.new(|cx| TextInput::new("Channels", "2", cx)),
            in_l2cap_mtu: cx.new(|cx| TextInput::new("MTU", "2048", cx)),
            in_l2cap_mps: cx.new(|cx| TextInput::new("MPS", "2048", cx)),
            in_l2cap_credits: cx.new(|cx| TextInput::new("Credits", "256", cx)),
            in_l2cap_data_hex: cx.new(|cx| TextInput::new("Payload hex...", "01 02 03 04 05 06 07 08", cx)),

            in_ancs_uid: cx.new(|cx| TextInput::new("Notification UID (e.g. 0x00000001)", "0x00000001", cx)),
            in_ancs_app_id: cx.new(|cx| TextInput::new("com.apple.MobileSMS", "com.apple.MobileSMS", cx)),

            in_adv_name: cx.new(|cx| TextInput::new("Local Name", "hciemu_ble", cx)),
            in_adv_min: cx.new(|cx| TextInput::new("Min ms", "100.0", cx)),
            in_adv_max: cx.new(|cx| TextInput::new("Max ms", "120.0", cx)),
            in_adv_data_hex: cx.new(|cx| TextInput::new("Adv Data Hex", "020106", cx)),
            in_adv_scan_rsp_hex: cx.new(|cx| TextInput::new("Scan Response Hex (optional)", "", cx)),

            in_bridge_src: cx.new(|cx| TextInput::new("usb:0", "usb:0", cx)),
            in_bridge_dst: cx.new(|cx| TextInput::new("tcp-server:127.0.0.1:9001", "tcp-server:127.0.0.1:9001", cx)),
            in_ellisys_host: cx.new(|cx| TextInput::new("127.0.0.1", "127.0.0.1", cx)),
            in_ellisys_port: cx.new(|cx| TextInput::new("24352", "24352", cx)),
            in_btsnoop_file: cx.new(|cx| TextInput::new("logs/hci_capture.log", "logs/hci_capture.log", cx)),
        }
    }

    fn val(&self, input: &Entity<TextInput>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = true;
        self.in_palette.update(cx, |inp, cx| inp.set_value("", cx));
        let handle = self.in_palette.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette_open = false;
        cx.notify();
    }

    fn execute_palette_cmd(&mut self, cmd_id: &str, snap: &DaemonSnapshot, cx: &mut Context<Self>) {
        self.palette_open = false;
        match cmd_id {
            "bt.on" => self.rpc.call("bt.on", json!({})),
            "bt.off" => self.rpc.call("bt.off", json!({})),
            "scan.start" => {
                self.view = NavView::Scan;
                let dur = parse_int(&self.val(&self.in_scan_duration, cx), 10);
                self.rpc.call("scan.start", json!({ "duration": dur, "active_scan": self.scan_active, "filter_duplicates": self.scan_filter_dups }));
            }
            "device.disconnect" => self.rpc.call("device.disconnect", json!({})),
            "gatt.discover" => {
                self.view = NavView::Gatt;
                self.rpc.call("gatt.discover", json!({}));
            }
            "gatt.mtu" => {
                self.view = NavView::Gatt;
                let mtu = parse_int(&self.val(&self.in_gatt_mtu, cx), 247);
                self.rpc.call("gatt.exchange_mtu", json!({ "mtu_size": mtu }));
            }
            "gatt.stop_burst" => {
                self.rpc.call("gatt.stop_burst_write", json!({}));
                self.rpc.call("gatt.stop_burst_read", json!({}));
            }
            "csv.toggle" => {
                self.rpc.call(if snap.csv_logging { "csv.stop" } else { "csv.start" }, json!({}));
            }
            "smp.pair" => {
                self.view = NavView::Security;
                self.rpc.call("smp.pair", json!({}));
            }
            "smp.secreq" => {
                self.view = NavView::Security;
                self.rpc.call("smp.security_request", json!({}));
            }
            "l2cap.server" => {
                self.view = NavView::L2cap;
                self.rpc.call("l2cap.start_server", json!({
                    "psm": parse_int(&self.val(&self.in_l2cap_psm, cx), 0x0080),
                    "mtu": parse_int(&self.val(&self.in_l2cap_mtu, cx), 2048),
                    "mps": parse_int(&self.val(&self.in_l2cap_mps, cx), 2048),
                    "max_credits": parse_int(&self.val(&self.in_l2cap_credits, cx), 256),
                }));
            }
            "l2cap.ecbfc" => {
                self.view = NavView::L2cap;
                self.rpc.call("l2cap.create_ecbfc", json!({
                    "psm": parse_int(&self.val(&self.in_l2cap_psm, cx), 0x0080),
                    "count": parse_int(&self.val(&self.in_l2cap_count, cx), 2),
                    "mtu": parse_int(&self.val(&self.in_l2cap_mtu, cx), 2048),
                    "mps": parse_int(&self.val(&self.in_l2cap_mps, cx), 2048),
                    "max_credits": parse_int(&self.val(&self.in_l2cap_credits, cx), 256),
                }));
            }
            "apple.init" => {
                self.view = NavView::Apple;
                self.rpc.call("apple.initialize", json!({ "discover_if_needed": true }));
            }
            "apple.ancs" => {
                self.view = NavView::Apple;
                self.rpc.call("apple.subscribe_ancs", json!({}));
            }
            "apple.ams" => {
                self.view = NavView::Apple;
                self.rpc.call("apple.subscribe_ams", json!({}));
            }
            "adv.toggle" => {
                self.view = NavView::Advertiser;
                self.rpc.call(if snap.advertising { "adv.stop" } else { "adv.start" }, json!({}));
            }
            "bridge.toggle" => {
                self.view = NavView::Bridge;
                self.rpc.call(
                    if snap.bridge.running { "bridge.stop" } else { "bridge.start" },
                    json!({ "source": self.val(&self.in_bridge_src, cx), "target": self.val(&self.in_bridge_dst, cx) }),
                );
            }
            "snoop.toggle" => {
                self.rpc.call("snoop.toggle", json!({ "enable": !snap.snoop.enabled }));
            }
            _ => {}
        }
        cx.notify();
    }

    fn btn(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        style: &str,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (bg, hover_bg, border_c, fg) = match style {
            "primary" => (theme::accent(), theme::accent_hover(), theme::accent(), theme::text_bright()),
            "danger" => (theme::danger_dim(), theme::danger(), theme::danger(), theme::text_bright()),
            "success" => (theme::success_dim(), theme::success(), theme::success(), theme::text_bright()),
            _ => (theme::bg_card(), theme::bg_hover(), theme::border(), theme::text_primary()),
        };

        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded_md()
            .bg(bg)
            .border_1()
            .border_color(border_c)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(label.into())
    }

    fn field(label: &str, input: Entity<TextInput>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .child(div().text_xs().text_color(theme::text_muted()).child(label.to_string()))
            .child(input)
    }

    fn render_header(&self, daemon_ok: bool, snap: &DaemonSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let bt_on = snap.bt_powered;
        let menu_item = |id: &'static str, label: &'static str, target: NavView, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_sm()
                .text_xs()
                .text_color(theme::text_muted())
                .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_bright()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view = target;
                    cx.notify();
                }))
                .child(label)
        };

        let header = div()
            .h(px(34.0))
            .w_full()
            .bg(theme::bg_chrome())
            .border_b_1()
            .border_color(theme::border())
            .pl_3()
            .flex()
            .items_center();

        if !daemon_ok {
            // While daemon is connecting, only allow dragging the titlebar + Min / Max / Close.
            return header
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .window_control_area(WindowControlArea::Drag)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded_sm()
                                .bg(theme::brand())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::text_bright())
                                .child("B"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("HCIEMU — Connecting to Daemon..."),
                        ),
                )
                .child(self.render_window_controls(cx));
        }

        header
            // Left: RSCode-style small orange brand icon + minimal top menu items
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .mr_1()
                            .rounded_sm()
                            .bg(theme::brand())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::text_bright())
                            .child("B"),
                    )
                    .child(menu_item("m-ble", "BLE", NavView::Scan, cx))
                    .child(menu_item("m-gatt", "GATT", NavView::Gatt, cx))
                    .child(menu_item("m-sec", "Security", NavView::Security, cx))
                    .child(menu_item("m-l2", "L2CAP", NavView::L2cap, cx))
                    .child(menu_item("m-ap", "Apple", NavView::Apple, cx))
                    .child(menu_item("m-sn", "Snoop", NavView::Bridge, cx)),
            )
            // Draggable spacer left of search bar
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            // Center: < > arrows + ultra-sleek centered Search pill (Ctrl+K)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("nav-prev")
                            .px_1()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .hover(|s| s.text_color(theme::text_bright()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let idx = NavView::ALL.iter().position(|&v| v == this.view).unwrap_or(0);
                                this.view = NavView::ALL[(idx + NavView::ALL.len() - 1) % NavView::ALL.len()];
                                cx.notify();
                            }))
                            .child("<"),
                    )
                    .child(
                        div()
                            .id("nav-next")
                            .px_1()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .hover(|s| s.text_color(theme::text_bright()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let idx = NavView::ALL.iter().position(|&v| v == this.view).unwrap_or(0);
                                this.view = NavView::ALL[(idx + 1) % NavView::ALL.len()];
                                cx.notify();
                            }))
                            .child(">"),
                    )
                    .child(
                        div()
                            .id("header-palette-trigger")
                            .w(px(340.0))
                            .h(px(23.0))
                            .px_2p5()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .hover(|s| s.border_color(theme::border_strong()))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx)))
                            .child(div().text_xs().text_color(theme::text_muted()).child("Search"))
                            .child(div().text_xs().text_color(theme::text_muted()).child("Ctrl+K")),
                    ),
            )
            // Draggable spacer right of search bar
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            // Right: whisper-quiet layout toggles, BT/Daemon pills, and native window controls
            .child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .gap_1()
                    .child(
                        div()
                            .id("btn-bt-power")
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(theme::bg_hover()))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(if bt_on { theme::text_bright() } else { theme::text_muted() })
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.rpc.call(if bt_on { "bt.off" } else { "bt.on" }, json!({}));
                            }))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(if bt_on { theme::success() } else { theme::text_muted() }),
                            )
                            .child(if bt_on { "BT ON" } else { "BT OFF" }),
                    )
                    .child(
                        div()
                            .id("btn-sidebar-toggle")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(14.0))
                                    .h(px(11.0))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(if self.sidebar_open { theme::text_bright() } else { theme::text_muted() })
                                    .flex()
                                    .child(
                                        div()
                                            .w(px(4.0))
                                            .h_full()
                                            .bg(if self.sidebar_open { theme::text_bright() } else { theme::bg_chrome() })
                                            .border_r_1()
                                            .border_color(if self.sidebar_open { theme::text_bright() } else { theme::text_muted() }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-panel-toggle")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(theme::bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.panel_open = !this.panel_open;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(14.0))
                                    .h(px(11.0))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(if self.panel_open { theme::text_bright() } else { theme::text_muted() })
                                    .flex()
                                    .flex_col()
                                    .justify_end()
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(4.0))
                                            .bg(if self.panel_open { theme::text_bright() } else { theme::bg_chrome() })
                                            .border_t_1()
                                            .border_color(if self.panel_open { theme::text_bright() } else { theme::text_muted() }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .mx_1()
                            .rounded_full()
                            .bg(theme::success()),
                    )
                    .child(self.render_window_controls(cx)),
            )
    }

    fn render_window_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .h_full()
            .child(
                div()
                    .id("win-min")
                    .w(px(38.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_bright()))
                    .cursor_pointer()
                    .on_click(|_, window, _| window.minimize_window())
                    .child("-"),
            )
            .child(
                div()
                    .id("win-max")
                    .w(px(38.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::bg_hover()))
                    .cursor_pointer()
                    .on_click(|_, window, _| window.zoom_window())
                    .child(
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .border_1()
                            .border_color(theme::text_muted()),
                    ),
            )
            .child(
                div()
                    .id("win-close")
                    .w(px(38.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::danger()).text_color(theme::text_bright()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.rpc.call("bridge.stop", json!({}));
                        this.daemon.shutdown();
                        window.remove_window();
                        cx.quit();
                    }))
                    .child("x"),
            )
    }

    fn render_connecting_overlay(
        &self,
        status: &str,
        steps: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let port = self.daemon_port;
        div()
            .id("daemon-connecting-overlay")
            .absolute()
            .top(px(34.0)) // Leaves 34px titlebar (drag + min/max/close) interactive!
            .left_0()
            .right_0()
            .bottom_0()
            .bg(theme::bg_backdrop())
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, _| {})
            .child(
                div()
                    .w(px(520.0))
                    .p_5()
                    .rounded_lg()
                    .bg(theme::bg_card())
                    .border_1()
                    .border_color(theme::border_strong())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(10.0))
                                    .h(px(10.0))
                                    .rounded_full()
                                    .bg(theme::warning()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_bright())
                                    .child("Connecting to HCIEMU Daemon..."),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_primary())
                            .child(status.to_string()),
                    )
                    .child(
                        div()
                            .id("daemon-steps-scroll")
                            .h(px(150.0))
                            .w_full()
                            .p_2p5()
                            .rounded_md()
                            .bg(theme::bg_root())
                            .border_1()
                            .border_color(theme::border())
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(steps.iter().map(|line| {
                                div()
                                    .text_xs()
                                    .text_color(if line.contains("ERROR") || line.contains("Traceback") {
                                        theme::danger()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(line.clone())
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("Controls unlock automatically once connected."),
                            )
                            .child(Self::btn(
                                "daemon-retry",
                                "Retry Launch",
                                "primary",
                                move |this, _, _| {
                                    this.daemon.start_if_needed(port, Arc::clone(&this.rpc.state));
                                },
                                cx,
                            )),
                    ),
            )
    }

    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let top_views = [
            NavView::Scan,
            NavView::Gatt,
            NavView::Security,
            NavView::L2cap,
            NavView::Apple,
            NavView::Advertiser,
        ];
        let act_item = |nav: NavView, cx: &mut Context<Self>| {
            let active = self.view == nav;
            div()
                .id(("act", nav as usize))
                .w_full()
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .border_l_2()
                .border_color(if active { theme::text_bright() } else { theme::bg_chrome() })
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active { theme::text_bright() } else { theme::text_muted() })
                .hover(|s| s.text_color(theme::text_bright()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view = nav;
                    cx.notify();
                }))
                .child(nav.code())
        };

        div()
            .w(px(44.0))
            .h_full()
            .bg(theme::bg_chrome())
            .border_r_1()
            .border_color(theme::border())
            .py_1()
            .flex()
            .flex_col()
            .justify_between()
            .items_center()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_0p5()
                    .children(top_views.into_iter().map(|nav| act_item(nav, cx))),
            )
            // Bottom gear icon (HCI Snoop / Bridge settings) just like RSCode
            .child(act_item(NavView::Bridge, cx))
    }

    fn render_sidebar(&self, snap: &DaemonSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col().gap_2().p_2p5();

        match self.view {
            NavView::Scan => {
                content = content
                    .child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("DEVICE FILTERS"))
                            .child(self.in_filter_name.clone())
                            .child(self.in_filter_addr.clone())
                            .child(
                                div()
                                    .flex()
                                    .gap_1p5()
                                    .child(Self::btn(
                                        "flt-apply",
                                        "Apply",
                                        "primary",
                                        |this, _, cx| {
                                            this.rpc.call("filters.set", json!({
                                                "name": this.val(&this.in_filter_name, cx),
                                                "address": this.val(&this.in_filter_addr, cx),
                                                "clear": false,
                                            }));
                                        },
                                        cx,
                                    ))
                                    .child(Self::btn(
                                        "flt-clear",
                                        "Clear",
                                        "default",
                                        |this, _, cx| {
                                            this.in_filter_name.update(cx, |i, cx| i.set_value("", cx));
                                            this.in_filter_addr.update(cx, |i, cx| i.set_value("", cx));
                                            this.rpc.call("filters.set", json!({ "clear": true }));
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child(format!("DISCOVERED ({})", snap.devices.len())),
                    );

                for (idx, dev) in snap.devices.iter().enumerate() {
                    let addr = dev.address.clone();
                    let is_conn = dev.connected;
                    content = content.child(
                        div()
                            .id(("dev-side", idx))
                            .p_2()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(if is_conn { theme::accent() } else { theme::border() })
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::bg_hover()))
                            .on_click(cx.listener(move |this, _, _, _| {
                                if is_conn {
                                    this.rpc.call("device.disconnect", json!({}));
                                } else {
                                    this.rpc.call("device.connect", json!({ "address": addr }));
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_bright())
                                    .child(dev.name.clone())
                                    .child(format!("{} dBm", dev.rssi)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .text_color(if is_conn { theme::success() } else { theme::text_muted() })
                                    .child(dev.address.clone())
                                    .child(if is_conn { "LINK" } else { "" }),
                            ),
                    );
                }
            }

            NavView::Gatt => {
                content = content.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(format!("GATT SERVICES ({})", snap.gatt_services.len())),
                );
                let active_handle = self.val(&self.in_gatt_handle, cx);
                for (s_idx, svc) in snap.gatt_services.iter().enumerate() {
                    let svc_label = if svc.name.is_empty() {
                        format!("SVC {}", svc.uuid)
                    } else {
                        format!("{} ({})", svc.name, svc.uuid)
                    };
                    content = content.child(
                        div()
                            .pt_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child(svc_label),
                    );
                    for (c_idx, ch) in svc.characteristics.iter().enumerate() {
                        let handle = ch.handle.clone();
                        let selected = active_handle.eq_ignore_ascii_case(&handle);
                        let ch_sub = if ch.name.is_empty() {
                            ch.uuid.clone()
                        } else {
                            format!("{} ({})", ch.name, ch.uuid)
                        };
                        content = content.child(
                            div()
                                .id(("char", s_idx * 1000 + c_idx))
                                .p_2()
                                .rounded_md()
                                .bg(if selected { theme::bg_hover() } else { theme::bg_card() })
                                .border_1()
                                .border_color(if selected { theme::accent() } else { theme::border() })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.in_gatt_handle.update(cx, |i, cx| i.set_value(handle.clone(), cx));
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text_bright())
                                        .child(ch.handle.clone())
                                        .child(if ch.subscribed { "● SUB" } else { "" }),
                                )
                                .child(div().text_xs().text_color(theme::text_muted()).child(ch_sub))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1()
                                        .pt_1()
                                        .children(ch.properties.iter().take(4).map(|p| {
                                            div()
                                                .px_1()
                                                .rounded_sm()
                                                .bg(theme::bg_root())
                                                .border_1()
                                                .border_color(theme::border())
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(p.clone())
                                        })),
                                ),
                        );
                    }
                }
            }

            NavView::Security => {
                content = content.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(format!("BONDED DEVICES ({})", snap.bonded_devices.len())),
                );
                for (idx, dev) in snap.bonded_devices.iter().enumerate() {
                    let bond_idx = idx + 1;
                    content = content.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_xs().text_color(theme::text_bright()).child(dev.address.clone()))
                            .child(Self::btn(
                                ("unpair", idx),
                                "Unpair",
                                "danger",
                                move |this, _, _| {
                                    this.rpc.call("smp.unpair", json!({ "index": bond_idx }));
                                },
                                cx,
                            )),
                    );
                }
            }

            NavView::L2cap => {
                content = content.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(format!("OPEN CHANNELS ({})", snap.l2cap_channels.len())),
                );
                for ch in &snap.l2cap_channels {
                    content = content.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .text_xs()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_color(theme::text_bright())
                                    .child(format!("CID {} (PSM {})", ch.source_cid, ch.psm))
                                    .child(div().text_color(theme::success()).child(ch.state.clone())),
                            )
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .child(format!("MTU {}/{} • Cred {}/{}", ch.mtu, ch.peer_mtu, ch.credits_ours, ch.credits_peer)),
                            ),
                    );
                }
            }

            NavView::Advertiser => {
                content = content
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("QUICK PRESETS"))
                    .child(Self::btn(
                        "preset-hrm",
                        "Heart Rate Peripheral",
                        "default",
                        |this, _, cx| {
                            this.in_adv_name.update(cx, |i, cx| i.set_value("HCIEMU_HRM", cx));
                            this.in_adv_data_hex.update(cx, |i, cx| i.set_value("02010603030D18", cx));
                        },
                        cx,
                    ))
                    .child(Self::btn(
                        "preset-std",
                        "Connectable HCIEMU",
                        "default",
                        |this, _, cx| {
                            this.in_adv_name.update(cx, |i, cx| i.set_value("hciemu_ble", cx));
                            this.in_adv_data_hex.update(cx, |i, cx| i.set_value("020106", cx));
                        },
                        cx,
                    ))
                    .child(Self::btn(
                        "preset-beacon",
                        "iBeacon (0x004C)",
                        "default",
                        |this, _, cx| {
                            this.in_adv_data_hex.update(cx, |i, cx| i.set_value("0201061AFF4C000215E2C56DB5DFFB48D2B060D0F5A71096E000010001C5", cx));
                        },
                        cx,
                    ));
            }

            _ => {
                content = content
                    .child(
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_bright()).child("Active Transport"))
                            .child(div().text_color(theme::success()).child(if snap.transport.is_empty() { "tcp-client:127.0.0.1:9001".to_string() } else { snap.transport.clone() })),
                    )
                    .child(
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_bright()).child("HCI Snoop"))
                            .child(div().text_color(theme::text_muted()).child(format!("Ellisys: {}:{}", snap.snoop.ellisys_host, snap.snoop.ellisys_port)))
                            .child(div().text_color(theme::text_muted()).child(format!("File: {}", snap.snoop.btsnoop_filename))),
                    );
            }
        }

        div()
            .w(px(self.sidebar_width))
            .h_full()
            .min_h_0()
            .bg(theme::bg_sidebar())
            .border_r_1()
            .border_color(theme::border())
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme::border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child(self.view.title().to_uppercase()),
                    ),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_view = self.view;
        div()
            .h(px(34.0))
            .w_full()
            .bg(theme::bg_sidebar())
            .border_b_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .children(NavView::ALL.into_iter().map(|nav| {
                        let active = self.view == nav;
                        div()
                            .id(("tab", nav as usize))
                            .h_full()
                            .px_3()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .border_r_1()
                            .border_color(theme::border())
                            .border_t_2()
                            .border_color(if active { theme::accent() } else { theme::bg_sidebar() })
                            .bg(if active { theme::bg_editor() } else { theme::bg_sidebar() })
                            .text_xs()
                            .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                            .text_color(if active { theme::text_bright() } else { theme::text_muted() })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.view = nav;
                                cx.notify();
                            }))
                            .child(nav.title())
                    })),
            )
            .child(
                div()
                    .pr_2()
                    .child(Self::btn(
                        "tab-popout-view",
                        "Pop Out",
                        "default",
                        move |this, _, cx| {
                            let daemon = Arc::clone(&this.daemon);
                            let port = this.daemon_port;
                            let rpc = Arc::clone(&this.rpc);
                            let bounds = Bounds::centered(None, size(px(1100.0), px(740.0)), cx);
                            let options = WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(bounds)),
                                titlebar: None,
                                window_decorations: Some(WindowDecorations::Client),
                                ..Default::default()
                            };
                            cx.open_window(options, move |_window, cx| {
                                cx.new(|cx| HciemuWorkbench::new_with_view(Arc::clone(&daemon), port, Arc::clone(&rpc), current_view, cx))
                            })
                            .detach();
                        },
                        cx,
                    )),
            )
    }

    fn render_workspace(&self, snap: &DaemonSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .pb_3()
            .border_b_1()
            .border_color(theme::border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(self.view.title()),
            );

        let body: AnyElement = match self.view {
            NavView::Scan => {
                let mut rows = div().flex().flex_col().gap_1();
                if snap.devices.is_empty() {
                    rows = rows.child(
                        div()
                            .p_3()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("No devices discovered yet. Click Start Scan or connect manually below."),
                    );
                } else {
                    for (idx, dev) in snap.devices.iter().enumerate() {
                        let addr = dev.address.clone();
                        let is_conn = dev.connected;
                        rows = rows.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(theme::bg_root())
                                .border_1()
                                .border_color(if is_conn { theme::accent() } else { theme::border() })
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(div().w(px(200.0)).font_weight(FontWeight::MEDIUM).text_color(theme::text_bright()).child(dev.name.clone()))
                                .child(div().w(px(160.0)).text_color(theme::text_muted()).child(dev.address.clone()))
                                .child(div().w(px(80.0)).text_color(theme::success()).child(format!("{} dBm", dev.rssi)))
                                .child(Self::btn(
                                    ("tbl-conn", idx),
                                    if is_conn { "Disconnect" } else { "Connect" },
                                    if is_conn { "danger" } else { "primary" },
                                    move |this, _, _| {
                                        if is_conn {
                                            this.rpc.call("device.disconnect", json!({}));
                                        } else {
                                            this.rpc.call("device.connect", json!({ "address": addr }));
                                        }
                                    },
                                    cx,
                                )),
                        );
                    }
                }

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Self::btn(
                                    "scan-start",
                                    "Start Scan",
                                    "primary",
                                    |this, _, cx| {
                                        let dur = parse_int(&this.val(&this.in_scan_duration, cx), 10);
                                        this.rpc.call("scan.start", json!({
                                            "duration": dur,
                                            "active_scan": this.scan_active,
                                            "filter_duplicates": this.scan_filter_dups,
                                        }));
                                    },
                                    cx,
                                ))
                                .child(Self::btn(
                                    "scan-disc",
                                    "Disconnect",
                                    "danger",
                                    |this, _, _| this.rpc.call("device.disconnect", json!({})),
                                    cx,
                                )),
                        ),
                    )
                    // Scan options + Manual connect row
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(div().w(px(100.0)).child(Self::field("Duration (s)", self.in_scan_duration.clone())))
                            .child(Self::btn(
                                "tog-active",
                                if self.scan_active { "Active: ON" } else { "Active: OFF" },
                                if self.scan_active { "success" } else { "default" },
                                |this, _, cx| { this.scan_active = !this.scan_active; cx.notify(); },
                                cx,
                            ))
                            .child(Self::btn(
                                "tog-dups",
                                if self.scan_filter_dups { "Filter Dups: ON" } else { "Filter Dups: OFF" },
                                if self.scan_filter_dups { "success" } else { "default" },
                                |this, _, cx| { this.scan_filter_dups = !this.scan_filter_dups; cx.notify(); },
                                cx,
                            ))
                            .child(Self::field("Manual BD_ADDR", self.in_manual_addr.clone()))
                            .child(Self::btn(
                                "manual-conn",
                                "Connect",
                                "primary",
                                |this, _, cx| {
                                    let addr = this.val(&this.in_manual_addr, cx);
                                    if !addr.is_empty() {
                                        this.rpc.call("device.connect", json!({ "address": addr }));
                                    }
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .child(rows),
                    )
                    .into_any_element()
            }

            NavView::Gatt => {
                let active_handle = self.val(&self.in_gatt_handle, cx);
                let found_char = snap
                    .gatt_services
                    .iter()
                    .flat_map(|s| s.characteristics.iter())
                    .find(|c| c.handle.eq_ignore_ascii_case(&active_handle));
                let last_val_text = match found_char {
                    Some(c) if !c.last_hex.is_empty() => format!("HEX: {}   |   ASCII: {}", c.last_hex, c.last_ascii),
                    _ => "No value read or notified yet for this handle.".to_string(),
                };
                let burst_on = snap.burst_write_active || snap.burst_read_active;

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Self::btn("gatt-discover", "Discover Services", "primary", |this, _, _| this.rpc.call("gatt.discover", json!({})), cx))
                                .child(div().w(px(72.0)).child(self.in_gatt_mtu.clone()))
                                .child(Self::btn("gatt-mtu", "Exchange MTU", "default", |this, _, cx| {
                                    let mtu = parse_int(&this.val(&this.in_gatt_mtu, cx), 247);
                                    this.rpc.call("gatt.exchange_mtu", json!({ "mtu_size": mtu }));
                                }, cx)),
                        ),
                    )
                    // 2-column grid: Read/Write + Burst Stress
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            // Left: Read / Write / Subscribe
                            .child(
                                div()
                                    .flex_1()
                                    .p_3()
                                    .rounded_md()
                                    .bg(theme::bg_card())
                                    .border_1()
                                    .border_color(theme::border())
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("CHARACTERISTIC READ / WRITE / SUBSCRIBE"))
                                    .child(Self::field("Handle (hex or dec)", self.in_gatt_handle.clone()))
                                    .child(
                                        div()
                                            .p_2()
                                            .rounded_md()
                                            .bg(theme::bg_root())
                                            .border_1()
                                            .border_color(theme::border())
                                            .text_xs()
                                            .text_color(theme::success())
                                            .child(last_val_text),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .child(Self::btn("g-read", "Read", "primary", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                this.rpc.call("gatt.read", json!({ "handle": h }));
                                            }, cx))
                                            .child(Self::btn("g-sub-n", "Notify", "default", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                this.rpc.call("gatt.subscribe", json!({ "handle": h }));
                                            }, cx))
                                            .child(Self::btn("g-sub-i", "Indicate", "default", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                this.rpc.call("gatt.subscribe_indications", json!({ "handle": h }));
                                            }, cx))
                                            .child(Self::btn("g-unsub", "Unsub", "danger", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                this.rpc.call("gatt.unsubscribe", json!({ "handle": h }));
                                            }, cx)),
                                    )
                                    .child(Self::field("Write Payload (Hex)", self.in_gatt_write_hex.clone()))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(Self::btn("g-write", "Write (Resp)", "primary", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                let v = this.val(&this.in_gatt_write_hex, cx);
                                                this.rpc.call("gatt.write", json!({ "handle": h, "hex_value": v }));
                                            }, cx))
                                            .child(Self::btn("g-wnr", "Write No Resp", "default", |this, _, cx| {
                                                let h = this.val(&this.in_gatt_handle, cx);
                                                let v = this.val(&this.in_gatt_write_hex, cx);
                                                this.rpc.call("gatt.write_no_response", json!({ "handle": h, "hex_value": v }));
                                            }, cx)),
                                    ),
                            )
                            // Right: Burst Read / Write Throughput Stress
                            .child(
                                div()
                                    .flex_1()
                                    .p_3()
                                    .rounded_md()
                                    .bg(theme::bg_card())
                                    .border_1()
                                    .border_color(theme::border())
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .flex()
                                            .justify_between()
                                            .text_xs()
                                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("BURST READ / WRITE STRESS"))
                                            .child(div().text_color(if burst_on { theme::success() } else { theme::text_muted() }).child(if burst_on { "● RUNNING" } else { "IDLE" })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(Self::field("Count (0 = infinite)", self.in_burst_count.clone()))
                                            .child(Self::field("Interval (ms)", self.in_burst_interval.clone())),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(Self::btn("b-wr", "Burst Write", "primary", |this, _, cx| {
                                                this.rpc.call("gatt.burst_write", json!({
                                                    "handle": this.val(&this.in_gatt_handle, cx),
                                                    "hex_value": this.val(&this.in_gatt_write_hex, cx),
                                                    "count": parse_int(&this.val(&this.in_burst_count, cx), 0),
                                                    "interval_ms": parse_int(&this.val(&this.in_burst_interval, cx), 50),
                                                }));
                                            }, cx))
                                            .child(Self::btn("b-wnr", "Burst WNR", "default", |this, _, cx| {
                                                this.rpc.call("gatt.burst_write_no_response", json!({
                                                    "handle": this.val(&this.in_gatt_handle, cx),
                                                    "hex_value": this.val(&this.in_gatt_write_hex, cx),
                                                    "count": parse_int(&this.val(&this.in_burst_count, cx), 0),
                                                    "interval_ms": parse_int(&this.val(&this.in_burst_interval, cx), 50),
                                                }));
                                            }, cx))
                                            .child(Self::btn("b-rd", "Burst Read", "default", |this, _, cx| {
                                                this.rpc.call("gatt.burst_read", json!({
                                                    "handle": this.val(&this.in_gatt_handle, cx),
                                                    "count": parse_int(&this.val(&this.in_burst_count, cx), 0),
                                                    "interval_ms": parse_int(&this.val(&this.in_burst_interval, cx), 50),
                                                }));
                                            }, cx))
                                            .child(Self::btn("b-stop", "Stop All Burst", "danger", |this, _, _| {
                                                this.rpc.call("gatt.stop_burst_write", json!({}));
                                                this.rpc.call("gatt.stop_burst_read", json!({}));
                                            }, cx)),
                                    ),
                            ),
                    )
                    .into_any_element()
            }

            NavView::Security => {
                let cfg = &snap.smp_config;
                let le_sc = cfg.get("le_secure_connections").and_then(|v| v.as_bool()).unwrap_or(true);
                let bonding = cfg.get("bonding_enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let mitm = cfg.get("mitm_required").and_then(|v| v.as_bool()).unwrap_or(false);
                let auto_pair = cfg.get("auto_pair_encrypt_on_security_request").and_then(|v| v.as_bool()).unwrap_or(true);
                let auto_enc = cfg.get("auto_encrypt_if_bonded").and_then(|v| v.as_bool()).unwrap_or(true);
                let auto_cccd = cfg.get("auto_restore_cccd_on_reconnect").and_then(|v| v.as_bool()).unwrap_or(true);
                let io_cap = cfg.get("io_capability").and_then(|v| v.as_str()).unwrap_or("KEYBOARD_DISPLAY").to_string();

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Self::btn("smp-pair", "Pair / Encrypt", "primary", |this, _, _| this.rpc.call("smp.pair", json!({})), cx))
                                .child(Self::btn("smp-sec", "Send Security Req", "default", |this, _, _| this.rpc.call("smp.security_request", json!({})), cx)),
                        ),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("SMP POLICY TOGGLES (CLICK TO UPDATE)"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(Self::btn("smp-sc", if le_sc { "LE Secure Conn: ON" } else { "LE Secure Conn: OFF" }, if le_sc { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "le_secure_connections": !le_sc }));
                                    }, cx))
                                    .child(Self::btn("smp-bond", if bonding { "Bonding: ON" } else { "Bonding: OFF" }, if bonding { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "bonding_enabled": !bonding }));
                                    }, cx))
                                    .child(Self::btn("smp-mitm", if mitm { "MITM: REQUIRED" } else { "MITM: NO" }, if mitm { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "mitm_required": !mitm }));
                                    }, cx))
                                    .child(Self::btn("smp-ap", if auto_pair { "Auto Pair: ON" } else { "Auto Pair: OFF" }, if auto_pair { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "auto_pair_encrypt": !auto_pair }));
                                    }, cx))
                                    .child(Self::btn("smp-ae", if auto_enc { "Auto Encrypt: ON" } else { "Auto Encrypt: OFF" }, if auto_enc { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "auto_encrypt_if_bonded": !auto_enc }));
                                    }, cx))
                                    .child(Self::btn("smp-cccd", if auto_cccd { "Restore CCCD: ON" } else { "Restore CCCD: OFF" }, if auto_cccd { "success" } else { "default" }, move |this, _, _| {
                                        this.rpc.call("smp.update_config", json!({ "auto_restore_cccd": !auto_cccd }));
                                    }, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .child(div().text_color(theme::text_muted()).child(format!("IO Capability: {io_cap}")))
                                    .child(Self::btn("smp-io-next", "Cycle IO Capability", "default", |this, _, cx| {
                                        this.io_cap_index = (this.io_cap_index + 1) % IO_CAPABILITIES.len();
                                        let next_io = IO_CAPABILITIES[this.io_cap_index];
                                        this.rpc.call("smp.update_config", json!({ "io_capability": next_io }));
                                        cx.notify();
                                    }, cx)),
                            ),
                    )
                    .into_any_element()
            }

            NavView::L2cap => {
                let mut ch_cards = div().flex().flex_wrap().gap_2();
                for (idx, ch) in snap.l2cap_channels.iter().enumerate() {
                    let cid = ch.source_cid;
                    ch_cards = ch_cards.child(
                        div()
                            .w(px(300.0))
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_bright())
                                    .child(format!("CID {} (PSM {})", cid, ch.psm))
                                    .child(div().text_color(theme::success()).child(ch.state.clone())),
                            )
                            .child(div().text_color(theme::text_muted()).child(format!("MTU {}/{} • Credits {}/{}", ch.mtu, ch.peer_mtu, ch.credits_ours, ch.credits_peer)))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(Self::btn(("l2-tx", idx), "Send Hex", "primary", move |this, _, cx| {
                                        this.rpc.call("l2cap.send_data", json!({ "source_cid": cid, "hex_data": this.val(&this.in_l2cap_data_hex, cx), "wait_drain": true }));
                                    }, cx))
                                    .child(Self::btn(("l2-cr", idx), "+8 Credits", "default", move |this, _, _| {
                                        this.rpc.call("l2cap.send_credits", json!({ "source_cid": cid, "credits": 8 }));
                                    }, cx))
                                    .child(Self::btn(("l2-re", idx), "Reconfig", "default", move |this, _, cx| {
                                        this.rpc.call("l2cap.reconfigure_ecbfc", json!({
                                            "source_cids": [cid],
                                            "mtu": parse_int(&this.val(&this.in_l2cap_mtu, cx), 2048),
                                            "mps": parse_int(&this.val(&this.in_l2cap_mps, cx), 2048),
                                        }));
                                    }, cx))
                                    .child(Self::btn(("l2-dc", idx), "Close", "danger", move |this, _, _| {
                                        this.rpc.call("l2cap.disconnect", json!({ "source_cid": cid }));
                                    }, cx)),
                            ),
                    );
                }

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Self::btn("l2-srv-start", "Start CBFC Server", "default", |this, _, cx| {
                                    this.rpc.call("l2cap.start_server", json!({
                                        "psm": parse_int(&this.val(&this.in_l2cap_psm, cx), 0x0080),
                                        "mtu": parse_int(&this.val(&this.in_l2cap_mtu, cx), 2048),
                                        "mps": parse_int(&this.val(&this.in_l2cap_mps, cx), 2048),
                                        "max_credits": parse_int(&this.val(&this.in_l2cap_credits, cx), 256),
                                    }));
                                }, cx))
                                .child(Self::btn("l2-cbfc", "Create CBFC", "default", |this, _, cx| {
                                    this.rpc.call("l2cap.create_cbfc", json!({
                                        "psm": parse_int(&this.val(&this.in_l2cap_psm, cx), 0x0080),
                                        "mtu": parse_int(&this.val(&this.in_l2cap_mtu, cx), 2048),
                                        "mps": parse_int(&this.val(&this.in_l2cap_mps, cx), 2048),
                                        "max_credits": parse_int(&this.val(&this.in_l2cap_credits, cx), 256),
                                    }));
                                }, cx))
                                .child(Self::btn("l2-ecbfc", "+ Create ECBFC Set", "primary", |this, _, cx| {
                                    this.rpc.call("l2cap.create_ecbfc", json!({
                                        "psm": parse_int(&this.val(&this.in_l2cap_psm, cx), 0x0080),
                                        "count": parse_int(&this.val(&this.in_l2cap_count, cx), 2),
                                        "mtu": parse_int(&this.val(&this.in_l2cap_mtu, cx), 2048),
                                        "mps": parse_int(&this.val(&this.in_l2cap_mps, cx), 2048),
                                        "max_credits": parse_int(&this.val(&this.in_l2cap_credits, cx), 256),
                                    }));
                                }, cx)),
                        ),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(Self::field("LE PSM", self.in_l2cap_psm.clone()))
                                    .child(Self::field("ECBFC Count", self.in_l2cap_count.clone()))
                                    .child(Self::field("MTU", self.in_l2cap_mtu.clone()))
                                    .child(Self::field("MPS", self.in_l2cap_mps.clone()))
                                    .child(Self::field("Credits", self.in_l2cap_credits.clone())),
                            )
                            .child(Self::field("TX Payload (Hex)", self.in_l2cap_data_hex.clone())),
                    )
                    .child(ch_cards)
                    .into_any_element()
            }

            NavView::Apple => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    header.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(Self::btn("ap-init", "Initialize Services", "primary", |this, _, _| this.rpc.call("apple.initialize", json!({ "discover_if_needed": true })), cx))
                            .child(Self::btn("ap-ancs", "Subscribe ANCS", "default", |this, _, _| this.rpc.call("apple.subscribe_ancs", json!({})), cx))
                            .child(Self::btn("ap-ams", "Subscribe AMS", "default", |this, _, _| this.rpc.call("apple.subscribe_ams", json!({})), cx)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .p_3()
                                .rounded_md()
                                .bg(theme::bg_card())
                                .border_1()
                                .border_color(theme::border())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("ANCS ACTIONS & ATTRIBUTES"))
                                .child(Self::field("Notification UID", self.in_ancs_uid.clone()))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(Self::btn("ancs-attr", "Fetch Attrs", "default", |this, _, cx| {
                                            this.rpc.call("apple.ancs_notification_attrs", json!({ "notification_uid": this.val(&this.in_ancs_uid, cx) }));
                                        }, cx))
                                        .child(Self::btn("ancs-pos", "Accept (Positive)", "success", |this, _, cx| {
                                            this.rpc.call("apple.ancs_action", json!({ "notification_uid": this.val(&this.in_ancs_uid, cx), "action": "positive" }));
                                        }, cx))
                                        .child(Self::btn("ancs-neg", "Dismiss (Negative)", "danger", |this, _, cx| {
                                            this.rpc.call("apple.ancs_action", json!({ "notification_uid": this.val(&this.in_ancs_uid, cx), "action": "negative" }));
                                        }, cx)),
                                )
                                .child(Self::field("App Identifier", self.in_ancs_app_id.clone()))
                                .child(Self::btn("ancs-app", "Fetch App Name", "default", |this, _, cx| {
                                    this.rpc.call("apple.ancs_app_attrs", json!({ "app_identifier": this.val(&this.in_ancs_app_id, cx) }));
                                }, cx)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .p_3()
                                .rounded_md()
                                .bg(theme::bg_card())
                                .border_1()
                                .border_color(theme::border())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("AMS REMOTE MEDIA CONTROLS"))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(Self::btn("ams-prev", "⏮ Prev", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "previous_track" })), cx))
                                        .child(Self::btn("ams-pp", "⏯ Play / Pause", "primary", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "toggle_play_pause" })), cx))
                                        .child(Self::btn("ams-next", "Next ⏭", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "next_track" })), cx))
                                        .child(Self::btn("ams-vd", "Vol -", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "volume_down" })), cx))
                                        .child(Self::btn("ams-vu", "Vol +", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "volume_up" })), cx))
                                        .child(Self::btn("ams-sb", "⏪ Skip -", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "skip_backward" })), cx))
                                        .child(Self::btn("ams-sf", "Skip + ⏩", "default", |this, _, _| this.rpc.call("apple.ams_command", json!({ "command": "skip_forward" })), cx)),
                                ),
                        ),
                )
                .into_any_element(),

            NavView::Advertiser => {
                let adv_on = snap.advertising;
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Self::btn("adv-apply", "Apply Config", "default", |this, _, cx| {
                                    let min_ms: f64 = this.val(&this.in_adv_min, cx).parse().unwrap_or(100.0);
                                    let max_ms: f64 = this.val(&this.in_adv_max, cx).parse().unwrap_or(120.0);
                                    this.rpc.call("adv.set_params", json!({ "interval_min_ms": min_ms, "interval_max_ms": max_ms, "connectable": this.adv_connectable }));
                                    this.rpc.call("adv.set_name", json!({ "enabled": this.adv_name_enabled, "name": this.val(&this.in_adv_name, cx) }));
                                    this.rpc.call("adv.set_data", json!({ "adv_data_hex": this.val(&this.in_adv_data_hex, cx), "scan_response_hex": this.val(&this.in_adv_scan_rsp_hex, cx) }));
                                }, cx))
                                .child(Self::btn("adv-toggle", if adv_on { "Stop Advertising" } else { "Start Advertising" }, if adv_on { "danger" } else { "primary" }, move |this, _, _| {
                                    this.rpc.call(if adv_on { "adv.stop" } else { "adv.start" }, json!({}));
                                }, cx)),
                        ),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(Self::field("Local Name", self.in_adv_name.clone()))
                                    .child(Self::field("Min Interval (ms)", self.in_adv_min.clone()))
                                    .child(Self::field("Max Interval (ms)", self.in_adv_max.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(Self::btn("adv-conn-tog", if self.adv_connectable { "Connectable: YES" } else { "Connectable: NO" }, if self.adv_connectable { "success" } else { "default" }, |this, _, cx| {
                                        this.adv_connectable = !this.adv_connectable;
                                        cx.notify();
                                    }, cx))
                                    .child(Self::btn("adv-name-tog", if self.adv_name_enabled { "Include Local Name: YES" } else { "Include Local Name: NO" }, if self.adv_name_enabled { "success" } else { "default" }, |this, _, cx| {
                                        this.adv_name_enabled = !this.adv_name_enabled;
                                        cx.notify();
                                    }, cx)),
                            )
                            .child(Self::field("Advertising Data (Hex)", self.in_adv_data_hex.clone()))
                            .child(Self::field("Scan Response Data (Hex)", self.in_adv_scan_rsp_hex.clone())),
                    )
                    .into_any_element()
            }

            NavView::Bridge => {
                let bridge_on = snap.bridge.running;
                let snoop_on = snap.snoop.enabled;
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        header.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Self::btn("br-tog", if bridge_on { "Stop Bridge" } else { "Start Bridge" }, if bridge_on { "danger" } else { "primary" }, move |this, _, cx| {
                                    this.rpc.call(
                                        if bridge_on { "bridge.stop" } else { "bridge.start" },
                                        json!({ "source": this.val(&this.in_bridge_src, cx), "target": this.val(&this.in_bridge_dst, cx) }),
                                    );
                                }, cx))
                                .child(Self::btn("sn-tog", if snoop_on { "Disable HCI Snoop" } else { "Enable HCI Snoop" }, if snoop_on { "danger" } else { "success" }, move |this, _, cx| {
                                    this.rpc.call("snoop.toggle", json!({
                                        "enable": !snoop_on,
                                        "ellisys_host": this.val(&this.in_ellisys_host, cx),
                                        "ellisys_port": parse_int(&this.val(&this.in_ellisys_port, cx), 24352),
                                        "btsnoop_filename": this.val(&this.in_btsnoop_file, cx),
                                    }));
                                }, cx)),
                        ),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme::bg_card())
                            .border_1()
                            .border_color(theme::border())
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::text_muted()).child("HCI BRIDGE & CAPTURE TARGETS"))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(Self::field("Bridge Source", self.in_bridge_src.clone()))
                                    .child(Self::field("Bridge Target", self.in_bridge_dst.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(Self::field("Ellisys Host", self.in_ellisys_host.clone()))
                                    .child(Self::field("Ellisys Port", self.in_ellisys_port.clone()))
                                    .child(Self::field("BTSnoop Capture File", self.in_btsnoop_file.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_xs().text_color(theme::text_muted()).child(format!("Debug Logging ({}):", snap.debug_mode)))
                                    .child(Self::btn("dbg-none", "None", "default", |this, _, _| this.rpc.call("debug.set", json!({ "mode": "none" })), cx))
                                    .child(Self::btn("dbg-con", "Console", "default", |this, _, _| this.rpc.call("debug.set", json!({ "mode": "console" })), cx))
                                    .child(Self::btn("dbg-file", "File", "default", |this, _, _| this.rpc.call("debug.set", json!({ "mode": "file" })), cx))
                                    .child(Self::btn("dbg-both", "Both", "default", |this, _, _| this.rpc.call("debug.set", json!({ "mode": "both" })), cx)),
                            ),
                    )
                    .into_any_element()
            }
        };

        div()
            .id("editor-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme::bg_editor())
            .p_4()
            .overflow_y_scroll()
            .child(body)
    }

    fn render_bottom_panel(
        &self,
        snap: &DaemonSnapshot,
        snoop: &[HciPacketEntry],
        notifs: &[NotificationEntry],
        debug_logs: &[DebugLogEntry],
        logs: &[LogEntry],
        panel_track_top: f32,
        panel_track_h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let csv_on = snap.csv_logging;
        let active_tab = self.panel_tab;
        let follow = self.panel_follow_live;
        let dragging_sb = self.dragging == Some(DragTarget::PanelScrollbar);

        let all_copy_text: String = match active_tab {
            PanelTab::Snoop => snoop.iter().map(format_snoop_line).collect::<Vec<_>>().join("\n"),
            PanelTab::Notifications => notifs.iter().map(format_notif_line).collect::<Vec<_>>().join("\n"),
            PanelTab::DebugConsole => debug_logs.iter().map(format_debug_line).collect::<Vec<_>>().join("\n"),
            PanelTab::Output => logs.iter().map(format_output_line).collect::<Vec<_>>().join("\n"),
        };

        let tab_btn = |id: &'static str, label: String, tab: PanelTab, cx: &mut Context<Self>| {
            let active = self.panel_tab == tab;
            div()
                .id(id)
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { theme::accent() } else { theme::bg_root() })
                .text_xs()
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if active { theme::text_bright() } else { theme::text_muted() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_tab = tab;
                    if this.panel_follow_live {
                        this.panel_scroll.scroll_to_bottom();
                    }
                    cx.notify();
                }))
                .child(label)
        };

        let body: AnyElement = match self.panel_tab {
            PanelTab::Snoop => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(snoop.iter().enumerate().map(|(i, p)| render_snoop_row(i, p)))
                .into_any_element(),

            PanelTab::Notifications => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(notifs.iter().enumerate().map(|(i, n)| render_notif_row(i, n)))
                .into_any_element(),

            PanelTab::DebugConsole => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(debug_logs.iter().enumerate().map(|(i, d)| render_debug_row(i, d)))
                .into_any_element(),

            PanelTab::Output => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(logs.iter().enumerate().map(|(i, e)| render_output_row(i, e)))
                .into_any_element(),
        };

        let (thumb_top, thumb_h, max_y) = compute_thumb(&self.panel_scroll, panel_track_h);

        let mut panel_box = div()
            .w_full()
            .min_h_0()
            .bg(theme::bg_root())
            .flex()
            .flex_col();

        if self.panel_maximized {
            panel_box = panel_box.flex_1();
        } else {
            panel_box = panel_box.h(px(self.panel_height));
        }

        panel_box
            .child(
                div()
                    .h(px(32.0))
                    .px_3()
                    .border_b_1()
                    .border_color(theme::border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(tab_btn("ptab-snoop", format!("HCI Snoop ({})", snoop.len()), PanelTab::Snoop, cx))
                            .child(tab_btn("ptab-notif", format!("Notifications ({})", notifs.len()), PanelTab::Notifications, cx))
                            .child(tab_btn("ptab-dbg", format!("Debug Console ({})", debug_logs.len()), PanelTab::DebugConsole, cx))
                            .child(tab_btn("ptab-out", format!("Output ({})", logs.len()), PanelTab::Output, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(Self::btn(
                                "btn-panel-live",
                                if follow { "v Live" } else { "v Follow" },
                                if follow { "success" } else { "default" },
                                |this, _, cx| {
                                    this.panel_follow_live = !this.panel_follow_live;
                                    if this.panel_follow_live {
                                        this.panel_scroll.scroll_to_bottom();
                                    }
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::btn(
                                "btn-panel-copy",
                                "Copy All",
                                "default",
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(all_copy_text.clone()));
                                },
                                cx,
                            ))
                            .child(Self::btn(
                                "btn-csv-toggle",
                                if csv_on { "● CSV REC" } else { "○ CSV Log" },
                                if csv_on { "danger" } else { "default" },
                                move |this, _, _| {
                                    this.rpc.call(if csv_on { "csv.stop" } else { "csv.start" }, json!({}));
                                },
                                cx,
                            ))
                            .child(Self::btn(
                                "btn-panel-popout",
                                "Pop Out",
                                "default",
                                move |this, _, cx| {
                                    let kind = match active_tab {
                                        PanelTab::Snoop => PopoutKind::Snoop,
                                        PanelTab::Notifications => PopoutKind::Notifications,
                                        PanelTab::DebugConsole => PopoutKind::DebugConsole,
                                        PanelTab::Output => PopoutKind::Output,
                                    };
                                    PopoutPanelWindow::open(Arc::clone(&this.rpc), kind, cx);
                                },
                                cx,
                            ))
                            .child(Self::btn(
                                "btn-panel-max",
                                if self.panel_maximized { "Restore" } else { "Maximize" },
                                "default",
                                |this, _, cx| {
                                    this.panel_maximized = !this.panel_maximized;
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(Self::btn(
                                "btn-panel-clear",
                                "Clear",
                                "default",
                                |this, _, cx| {
                                    match this.panel_tab {
                                        PanelTab::Snoop => this.rpc.clear_snoop(),
                                        PanelTab::Notifications => this.rpc.clear_notifications(),
                                        PanelTab::DebugConsole => this.rpc.clear_debug_logs(),
                                        PanelTab::Output => this.rpc.clear_logs(),
                                    }
                                    cx.notify();
                                },
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("panel-scroll")
                            .track_scroll(&self.panel_scroll)
                            .flex_1()
                            .min_h_0()
                            .h_full()
                            .p_2()
                            .overflow_y_scroll()
                            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                                let dy: f32 = event.delta.pixel_delta(px(16.0)).y.into();
                                if dy > 0.0 && this.panel_follow_live {
                                    this.panel_follow_live = false;
                                    cx.notify();
                                }
                            }))
                            .child(body),
                    )
                    // Visible draggable scrollbar track + thumb
                    .child(
                        div()
                            .id("panel-sb-track")
                            .w(px(10.0))
                            .h_full()
                            .bg(theme::bg_chrome())
                            .border_l_1()
                            .border_color(theme::border())
                            .relative()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    this.dragging = Some(DragTarget::PanelScrollbar);
                                    let y: f32 = event.position.y.into();
                                    let max_scroll: f32 = this.panel_scroll.max_offset().y.into();
                                    if max_scroll > 1.0 && panel_track_h > 10.0 {
                                        let ratio = ((y - panel_track_top) / panel_track_h).clamp(0.0, 1.0);
                                        this.panel_scroll.set_offset(point(px(0.0), px(-(ratio * max_scroll))));
                                        this.panel_follow_live = ratio >= 0.96;
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(thumb_top))
                                    .left(px(2.0))
                                    .w(px(6.0))
                                    .h(px(thumb_h))
                                    .rounded_full()
                                    .bg(if max_y > 1.0 {
                                        if dragging_sb { theme::accent() } else { theme::border_strong() }
                                    } else {
                                        theme::bg_chrome()
                                    }),
                            ),
                    ),
            )
    }

    fn render_status_bar(&self, daemon_ok: bool, snap: &DaemonSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let conn = snap
            .connected_peer
            .as_deref()
            .map(|p| format!("● Connected: {p}"))
            .unwrap_or_else(|| "○ Disconnected".to_string());
        let snoop_on = snap.snoop.enabled;

        div()
            .h(px(22.0))
            .w_full()
            .bg(theme::bg_chrome())
            .border_t_1()
            .border_color(theme::border())
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(theme::text_muted())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .text_color(if daemon_ok { theme::text_primary() } else { theme::warning() })
                            .child(format!("Bridge: {}", if snap.bridge.running { "ON" } else { "OFF" })),
                    )
                    .child(conn)
                    .child(format!("MTU {}", if snap.mtu > 0 { snap.mtu } else { 23 })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .id("sb-snoop")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::text_bright()))
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.rpc.call("snoop.toggle", json!({ "enable": !snoop_on }));
                            }))
                            .child(format!("Snoop: {}", if snoop_on { "ON" } else { "OFF" })),
                    )
                    .child(format!("Adv: {}", if snap.advertising { "ON" } else { "OFF" }))
                    .child("GPUI DX11"),
            )
    }

    fn render_palette_modal(&self, snap: &DaemonSnapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.val(&self.in_palette, cx).to_lowercase();
        let snap_clone = snap.clone();

        let matches: Vec<PaletteCommand> = PALETTE_COMMANDS
            .iter()
            .copied()
            .filter(|c| {
                query.is_empty()
                    || c.label.to_lowercase().contains(&query)
                    || c.category.to_lowercase().contains(&query)
            })
            .take(10)
            .collect();

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .bg(theme::bg_backdrop())
            .flex()
            .justify_center()
            .pt(px(64.0))
            .on_click(cx.listener(|this, _, _, cx| this.close_palette(cx)))
            .child(
                div()
                    .id("palette-box")
                    .w(px(520.0))
                    .bg(theme::bg_card())
                    .border_1()
                    .border_color(theme::accent())
                    .rounded_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_click(|_, _, _| {})
                    .child(
                        div()
                            .p_2p5()
                            .border_b_1()
                            .border_color(theme::border())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(theme::accent_hover()).child(">"))
                            .child(div().flex_1().child(self.in_palette.clone()))
                            .child(Self::btn("pal-esc", "ESC", "default", |this, _, cx| this.close_palette(cx), cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .children(matches.into_iter().enumerate().map(|(i, cmd)| {
                                let s = snap_clone.clone();
                                div()
                                    .id(("pal-item", i))
                                    .px_3()
                                    .py_2()
                                    .border_b_1()
                                    .border_color(theme::border())
                                    .hover(|st| st.bg(theme::bg_hover()))
                                    .cursor_pointer()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.execute_palette_cmd(cmd.id, &s, cx);
                                    }))
                                    .child(div().text_color(theme::text_bright()).child(cmd.label))
                                    .child(div().text_color(theme::text_muted()).child(cmd.category))
                            })),
                    ),
            )
    }

    fn render_pairing_modal(&self, prompt: &PairingPrompt, cx: &mut Context<Self>) -> impl IntoElement {
        let req_id_ok = prompt.request_id.clone();
        let req_id_no = prompt.request_id.clone();
        let is_passkey = prompt.kind == "passkey";
        let is_display = prompt.kind == "display";

        let mut card = div()
            .w(px(420.0))
            .p_4()
            .rounded_lg()
            .bg(theme::bg_card())
            .border_1()
            .border_color(theme::accent())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_bright())
                    .child(prompt.title.clone()),
            )
            .child(div().text_xs().text_color(theme::text_primary()).child(prompt.message.clone()));

        if let Some(ref code) = prompt.code {
            card = card.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(theme::bg_root())
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .justify_center()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::success())
                    .child(code.clone()),
            );
        }

        if is_passkey {
            card = card.child(self.in_pairing_passkey.clone());
        }

        card = card.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(Self::btn(
                    "pair-reject",
                    if is_display { "Close" } else { "Reject" },
                    "danger",
                    move |this, _, cx| {
                        this.rpc.call("pairing.respond", json!({ "request_id": req_id_no, "accepted": false }));
                        this.rpc.dismiss_pairing();
                        cx.notify();
                    },
                    cx,
                ))
                .child(Self::btn(
                    "pair-accept",
                    if is_display { "Done" } else { "Accept / Confirm" },
                    "primary",
                    move |this, _, cx| {
                        let pk = if is_passkey { Some(this.val(&this.in_pairing_passkey, cx)) } else { None };
                        this.rpc.call("pairing.respond", json!({ "request_id": req_id_ok, "accepted": true, "passkey": pk }));
                        this.rpc.dismiss_pairing();
                        cx.notify();
                    },
                    cx,
                )),
        );

        div()
            .absolute()
            .inset_0()
            .bg(theme::bg_backdrop())
            .flex()
            .items_center()
            .justify_center()
            .child(card)
    }
}

impl Focusable for HciemuWorkbench {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HciemuWorkbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (daemon_ok, connect_status, daemon_steps, snap, logs, debug_logs, snoop, notifs, pairing) = {
            let st = self.rpc.state.lock().unwrap();
            (
                st.daemon_connected,
                st.connect_status.clone(),
                st.daemon_steps.iter().cloned().collect::<Vec<_>>(),
                st.snapshot.clone(),
                st.logs.iter().cloned().collect::<Vec<_>>(),
                st.debug_logs.iter().cloned().collect::<Vec<_>>(),
                st.snoop_packets.iter().cloned().collect::<Vec<_>>(),
                st.notifications.iter().cloned().collect::<Vec<_>>(),
                st.pairing_prompt.clone(),
            )
        };

        let win_height: f32 = window.viewport_size().height.into();
        let panel_actual_h = if self.panel_maximized {
            (win_height - 34.0 - 34.0 - 22.0).max(120.0)
        } else {
            self.panel_height
        };
        let panel_track_top = win_height - 22.0 - panel_actual_h + 32.0;
        let panel_track_h = (panel_actual_h - 32.0).max(40.0);
        let dragging_sidebar = self.dragging == Some(DragTarget::SidebarWidth);
        let dragging_panel = self.dragging == Some(DragTarget::PanelHeight);

        let mut center = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_tabs(cx));

        if !(self.panel_open && self.panel_maximized) {
            center = center.child(self.render_workspace(&snap, cx));
        }

        if self.panel_open {
            if !self.panel_maximized {
                // Horizontal hairline draggable splitter above Bottom Panel
                center = center.child(
                    div()
                        .id("splitter-bottom")
                        .h(px(3.0))
                        .w_full()
                        .bg(if dragging_panel { theme::accent() } else { theme::border() })
                        .hover(|s| s.bg(theme::accent()))
                        .cursor_row_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dragging = Some(DragTarget::PanelHeight);
                                cx.notify();
                            }),
                        ),
                );
            }
            center = center.child(self.render_bottom_panel(
                &snap,
                &snoop,
                &notifs,
                &debug_logs,
                &logs,
                panel_track_top,
                panel_track_h,
                cx,
            ));
        }

        let mut middle = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .overflow_hidden()
            .child(self.render_activity_bar(cx));

        if self.sidebar_open {
            middle = middle
                .child(self.render_sidebar(&snap, cx))
                // Vertical hairline draggable splitter between Sidebar & Main Workspace
                .child(
                    div()
                        .id("splitter-sidebar")
                        .w(px(3.0))
                        .h_full()
                        .bg(if dragging_sidebar { theme::accent() } else { theme::border() })
                        .hover(|s| s.bg(theme::accent()))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.dragging = Some(DragTarget::SidebarWidth);
                                cx.notify();
                            }),
                        ),
                );
        }
        middle = middle.child(center);

        let mut root = div()
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(target) = this.dragging else { return };
                match target {
                    DragTarget::SidebarWidth => {
                        let x: f32 = event.position.x.into();
                        this.sidebar_width = (x - 50.0).clamp(180.0, 560.0);
                        cx.notify();
                    }
                    DragTarget::PanelHeight => {
                        let y: f32 = event.position.y.into();
                        let new_h = win_height - y - 22.0;
                        this.panel_height = new_h.clamp(110.0, (win_height - 180.0).max(160.0));
                        cx.notify();
                    }
                    DragTarget::PanelScrollbar => {
                        let y: f32 = event.position.y.into();
                        let max_scroll: f32 = this.panel_scroll.max_offset().y.into();
                        if max_scroll > 1.0 && panel_track_h > 10.0 {
                            let ratio = ((y - panel_track_top) / panel_track_h).clamp(0.0, 1.0);
                            this.panel_scroll.set_offset(point(px(0.0), px(-(ratio * max_scroll))));
                            this.panel_follow_live = ratio >= 0.96;
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging.is_some() {
                        this.dragging = None;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if !daemon_ok {
                    return;
                }
                let ks = &event.keystroke;
                let ctrl = ks.modifiers.control || ks.modifiers.platform;
                if ctrl && ks.key.eq_ignore_ascii_case("k") {
                    if this.palette_open {
                        this.close_palette(cx);
                    } else {
                        this.open_palette(window, cx);
                    }
                } else if ctrl && ks.key.eq_ignore_ascii_case("b") {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                } else if ks.key == "escape" && this.palette_open {
                    this.close_palette(cx);
                }
            }))
            .bg(theme::bg_root())
            .text_color(theme::text_primary())
            .flex()
            .flex_col()
            .child(self.render_header(daemon_ok, &snap, cx))
            .child(middle)
            .child(self.render_status_bar(daemon_ok, &snap, cx));

        if !daemon_ok {
            root = root.child(self.render_connecting_overlay(&connect_status, &daemon_steps, cx));
        } else {
            if self.palette_open {
                root = root.child(self.render_palette_modal(&snap, cx));
            }
            if let Some(ref prompt) = pairing {
                root = root.child(self.render_pairing_modal(prompt, cx));
            }
        }

        root
    }
}

fn main() {
    let port: u16 = std::env::var("HCIEMU_DAEMON_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(9876);
    let ws_url = std::env::var("HCIEMU_DAEMON_URL")
        .unwrap_or_else(|_| format!("ws://127.0.0.1:{port}"));

    let rpc = RpcClient::spawn(ws_url);
    // Auto-spawn Python Bumble daemon if not already running; auto-stops on exit.
    let daemon = Arc::new(ManagedDaemon::ensure_running(port, Arc::clone(&rpc.state)));

    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1340.0), px(860.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };

        cx.open_window(options, move |_window, cx| {
            cx.new(|cx| HciemuWorkbench::new_with_view(Arc::clone(&daemon), port, Arc::clone(&rpc), NavView::Scan, cx))
        })
        .detach();
    });
}
