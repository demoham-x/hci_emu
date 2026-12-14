//! Frameless RSCode-style floating pop-out window + shared copyable/scrollable
//! row helpers for live panels (HCI Snoop, Notifications, Debug Console, Output).

use crate::rpc::{DebugLogEntry, HciPacketEntry, LogEntry, NotificationEntry, RpcClient};
use crate::theme;
use gpui::*;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoutKind {
    Snoop,
    Notifications,
    DebugConsole,
    Output,
}

impl PopoutKind {
    pub fn tab_label(self) -> &'static str {
        match self {
            PopoutKind::Snoop => "hci-snoop",
            PopoutKind::Notifications => "notifications",
            PopoutKind::DebugConsole => "debug-console",
            PopoutKind::Output => "output",
        }
    }
}

pub fn format_snoop_line(pkt: &HciPacketEntry) -> String {
    match pkt.kind.as_str() {
        "header" => format!("{} I bumble.bridge: [{}] {}", pkt.ts, pkt.dir, pkt.summary),
        "detail" => {
            let pad = " ".repeat(pkt.indent.max(2));
            if pkt.key.is_empty() {
                format!("{pad}{}", pkt.summary)
            } else if pkt.summary.is_empty() {
                format!("{pad}{}", pkt.key)
            } else {
                format!("{pad}{:<24} {}", pkt.key, pkt.summary)
            }
        }
        _ => pkt.summary.clone(),
    }
}

pub fn format_notif_line(n: &NotificationEntry) -> String {
    format!(
        "{} {} [{}] {} {} {}",
        n.ts, n.handle, n.event_type, n.hex, n.ascii, n.description
    )
}

pub fn format_debug_line(d: &DebugLogEntry) -> String {
    format!("{} {:<7} [{}] {}", d.ts, d.level, d.source, d.message)
}

pub fn format_output_line(entry: &LogEntry) -> String {
    format!("{} {:<4} {}", entry.ts, entry.level, entry.message)
}

/// Renders a single BRIDGE.bat-style color-coded HCI Snoop line (click to copy).
pub fn render_snoop_row(idx: usize, pkt: &HciPacketEntry) -> AnyElement {
    let copy_text = format_snoop_line(pkt);
    let inner: AnyElement = match pkt.kind.as_str() {
        "header" => {
            let name_color = match pkt.proto.as_str() {
                "CMD" => theme::success(),
                "EVT" => theme::purple(),
                _ => theme::cyan(),
            };
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .pt_0p5()
                .font_family("Consolas")
                .text_xs()
                .child(div().text_color(theme::success()).child(format!("{} I bumble.bridge:", pkt.ts)))
                .child(div().text_color(theme::accent()).child(format!("[{}]", pkt.dir)))
                .child(div().font_weight(FontWeight::MEDIUM).text_color(name_color).child(pkt.summary.clone()))
                .into_any_element()
        }
        "detail" => {
            let pad_left = px((pkt.indent.max(2) as f32) * 7.5);
            let mut row = div()
                .pl(pad_left)
                .flex()
                .items_center()
                .gap_2()
                .font_family("Consolas")
                .text_xs();
            if !pkt.key.is_empty() {
                row = row.child(
                    div()
                        .min_w(px(165.0))
                        .text_color(theme::cyan())
                        .child(pkt.key.clone()),
                );
            }
            if !pkt.summary.is_empty() {
                let val_color = if pkt.summary == "SUCCESS" {
                    theme::success()
                } else {
                    theme::text_bright()
                };
                row = row.child(div().text_color(val_color).child(pkt.summary.clone()));
            }
            row.into_any_element()
        }
        _ => div()
            .font_family("Consolas")
            .text_xs()
            .text_color(theme::text_primary())
            .child(pkt.summary.clone())
            .into_any_element(),
    };

    div()
        .id(("snoop-row", idx))
        .w_full()
        .px_1()
        .rounded_sm()
        .hover(|s| s.bg(theme::bg_hover()))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
        })
        .child(inner)
        .into_any_element()
}

pub fn render_notif_row(idx: usize, n: &NotificationEntry) -> AnyElement {
    let copy_text = format_notif_line(n);
    div()
        .id(("notif-row", idx))
        .w_full()
        .px_1()
        .rounded_sm()
        .hover(|s| s.bg(theme::bg_hover()))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
        })
        .flex()
        .items_center()
        .gap_2()
        .font_family("Consolas")
        .text_xs()
        .child(div().text_color(theme::text_muted()).child(n.ts.clone()))
        .child(div().text_color(theme::accent()).child(n.handle.clone()))
        .child(div().text_color(theme::warning()).child(n.event_type.clone()))
        .child(div().text_color(theme::text_primary()).child(n.hex.clone()))
        .child(div().text_color(theme::success()).child(n.ascii.clone()))
        .child(div().text_color(theme::text_muted()).child(n.description.clone()))
        .into_any_element()
}

pub fn render_debug_row(idx: usize, d: &DebugLogEntry) -> AnyElement {
    let copy_text = format_debug_line(d);
    let lvl_color = match d.level.as_str() {
        "ERROR" | "CRITICAL" | "STDERR" => theme::danger(),
        "WARNING" | "BRIDGE" => theme::warning(),
        "DEBUG" => theme::accent(),
        _ => theme::success(),
    };
    div()
        .id(("dbg-row", idx))
        .w_full()
        .px_1()
        .rounded_sm()
        .hover(|s| s.bg(theme::bg_hover()))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
        })
        .flex()
        .items_center()
        .gap_2()
        .font_family("Consolas")
        .text_xs()
        .child(div().text_color(theme::text_muted()).child(d.ts.clone()))
        .child(div().w(px(58.0)).text_color(lvl_color).child(d.level.clone()))
        .child(div().text_color(theme::text_muted()).child(format!("[{}]", d.source)))
        .child(div().text_color(theme::text_primary()).child(d.message.clone()))
        .into_any_element()
}

pub fn render_output_row(idx: usize, entry: &LogEntry) -> AnyElement {
    let copy_text = format_output_line(entry);
    let lvl_color = match entry.level.as_str() {
        "OK" => theme::success(),
        "WARN" => theme::warning(),
        "ERR" => theme::danger(),
        _ => theme::accent(),
    };
    div()
        .id(("out-row", idx))
        .w_full()
        .px_1()
        .rounded_sm()
        .hover(|s| s.bg(theme::bg_hover()))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
        })
        .flex()
        .gap_2()
        .font_family("Consolas")
        .text_xs()
        .child(div().text_color(theme::text_muted()).child(entry.ts.clone()))
        .child(div().w(px(40.0)).text_color(lvl_color).child(entry.level.clone()))
        .child(div().text_color(theme::text_primary()).child(entry.message.clone()))
        .into_any_element()
}

/// Computes scrollbar thumb `(top_px, height_px)` for a vertical track.
pub fn compute_thumb(handle: &ScrollHandle, track_h: f32) -> (f32, f32, f32) {
    let max_y: f32 = handle.max_offset().y.into();
    let cur_y: f32 = (-handle.offset().y).into();
    if max_y <= 1.0 || track_h <= 20.0 {
        return (0.0, track_h.max(24.0), 0.0);
    }
    let ratio = (cur_y / max_y).clamp(0.0, 1.0);
    let visible_frac = (track_h / (track_h + max_y)).clamp(0.14, 0.85);
    let thumb_h = (track_h * visible_frac).max(24.0);
    let travel = (track_h - thumb_h).max(0.0);
    (ratio * travel, thumb_h, max_y)
}

pub struct PopoutPanelWindow {
    rpc: Arc<RpcClient>,
    kind: PopoutKind,
    scroll_handle: ScrollHandle,
    follow_live: bool,
    dragging_sb: bool,
    last_seen_version: u64,
}

impl PopoutPanelWindow {
    pub fn open(rpc: Arc<RpcClient>, kind: PopoutKind, cx: &mut App) {
        let bounds = Bounds::centered(None, size(px(860.0), px(520.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        cx.open_window(options, move |_window, cx| {
            cx.new(|cx| Self::new(Arc::clone(&rpc), kind, cx))
        })
        .detach();
    }

    fn new(rpc: Arc<RpcClient>, kind: PopoutKind, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let should_quit = this
                .update(cx, |view, cx| {
                    let ver = view.rpc.state.lock().unwrap().version;
                    if ver != view.last_seen_version {
                        view.last_seen_version = ver;
                        if view.follow_live {
                            view.scroll_handle.scroll_to_bottom();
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

        let scroll_handle = ScrollHandle::new();
        scroll_handle.scroll_to_bottom();

        Self {
            rpc,
            kind,
            scroll_handle,
            follow_live: true,
            dragging_sb: false,
            last_seen_version: 0,
        }
    }

    fn scroll_to_track_y(&mut self, mouse_y: f32, track_top: f32, track_h: f32) {
        let max_y: f32 = self.scroll_handle.max_offset().y.into();
        if max_y <= 1.0 || track_h <= 10.0 {
            return;
        }
        let ratio = ((mouse_y - track_top) / track_h).clamp(0.0, 1.0);
        self.scroll_handle.set_offset(point(px(0.0), px(-(ratio * max_y))));
        self.follow_live = ratio >= 0.96;
    }
}

impl Render for PopoutPanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (csv_on, snoop, notifs, debug_logs, logs) = {
            let st = self.rpc.state.lock().unwrap();
            (
                st.snapshot.csv_logging,
                st.snoop_packets.iter().cloned().collect::<Vec<_>>(),
                st.notifications.iter().cloned().collect::<Vec<_>>(),
                st.debug_logs.iter().cloned().collect::<Vec<_>>(),
                st.logs.iter().cloned().collect::<Vec<_>>(),
            )
        };

        let kind = self.kind;
        let all_copy_text: String = match kind {
            PopoutKind::Snoop => snoop.iter().map(format_snoop_line).collect::<Vec<_>>().join("\n"),
            PopoutKind::Notifications => notifs.iter().map(format_notif_line).collect::<Vec<_>>().join("\n"),
            PopoutKind::DebugConsole => debug_logs.iter().map(format_debug_line).collect::<Vec<_>>().join("\n"),
            PopoutKind::Output => logs.iter().map(format_output_line).collect::<Vec<_>>().join("\n"),
        };

        let body: AnyElement = match kind {
            PopoutKind::Snoop => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(snoop.iter().enumerate().map(|(i, p)| render_snoop_row(i, p)))
                .into_any_element(),

            PopoutKind::Notifications => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(notifs.iter().enumerate().map(|(i, n)| render_notif_row(i, n)))
                .into_any_element(),

            PopoutKind::DebugConsole => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(debug_logs.iter().enumerate().map(|(i, d)| render_debug_row(i, d)))
                .into_any_element(),

            PopoutKind::Output => div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(logs.iter().enumerate().map(|(i, e)| render_output_row(i, e)))
                .into_any_element(),
        };

        let win_h: f32 = window.viewport_size().height.into();
        let track_top = 66.0_f32;
        let track_h = (win_h - track_top - 4.0).max(40.0);
        let (thumb_top, thumb_h, max_y) = compute_thumb(&self.scroll_handle, track_h);

        let mut tab_actions = div().flex().items_center().gap_1().pr_2();
        if kind == PopoutKind::Notifications {
            tab_actions = tab_actions.child(
                div()
                    .id("pop-csv")
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .text_color(if csv_on { theme::danger() } else { theme::text_muted() })
                    .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_bright()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.rpc.call(if csv_on { "csv.stop" } else { "csv.start" }, json!({}));
                    }))
                    .child(if csv_on { "● CSV" } else { "CSV" }),
            );
        }
        tab_actions = tab_actions
            .child(
                div()
                    .id("pop-live")
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .bg(if self.follow_live { theme::success_dim() } else { theme::bg_chrome() })
                    .border_1()
                    .border_color(if self.follow_live { theme::success() } else { theme::border() })
                    .text_xs()
                    .text_color(if self.follow_live { theme::success() } else { theme::text_muted() })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.follow_live = !this.follow_live;
                        if this.follow_live {
                            this.scroll_handle.scroll_to_bottom();
                        }
                        cx.notify();
                    }))
                    .child(if self.follow_live { "v Live" } else { "v Follow" }),
            )
            .child(
                div()
                    .id("pop-copy")
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_bright()))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(all_copy_text.clone()));
                    })
                    .child("Copy All"),
            )
            .child(
                div()
                    .id("pop-clear")
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::bg_hover()).text_color(theme::text_bright()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match kind {
                            PopoutKind::Snoop => this.rpc.clear_snoop(),
                            PopoutKind::Notifications => this.rpc.clear_notifications(),
                            PopoutKind::DebugConsole => this.rpc.clear_debug_logs(),
                            PopoutKind::Output => this.rpc.clear_logs(),
                        }
                        cx.notify();
                    }))
                    .child("Clear"),
            );

        div()
            .size_full()
            .bg(theme::bg_root())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text_primary())
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.dragging_sb {
                    let y: f32 = event.position.y.into();
                    this.scroll_to_track_y(y, track_top, track_h);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_sb {
                        this.dragging_sb = false;
                        cx.notify();
                    }
                }),
            )
            // Frameless RSCode-style custom titlebar
            .child(
                div()
                    .h(px(34.0))
                    .w_full()
                    .bg(theme::bg_chrome())
                    .border_b_1()
                    .border_color(theme::border())
                    .pl_3()
                    .flex()
                    .items_center()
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
                                    .child(format!("HCIEMU — {}", kind.tab_label())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h_full()
                            .child(
                                div()
                                    .id("pop-min")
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
                                    .id("pop-max")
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
                                    .id("pop-close")
                                    .w(px(38.0))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .hover(|s| s.bg(theme::danger()).text_color(theme::text_bright()))
                                    .cursor_pointer()
                                    .on_click(|_, window, _| window.remove_window())
                                    .child("x"),
                            ),
                    ),
            )
            // Minimal RSCode tab strip
            .child(
                div()
                    .h(px(32.0))
                    .w_full()
                    .bg(theme::bg_chrome())
                    .border_b_1()
                    .border_color(theme::border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .h_full()
                            .px_3()
                            .bg(theme::bg_root())
                            .border_r_1()
                            .border_color(theme::border())
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(theme::text_bright())
                            .child(kind.tab_label())
                            .child(
                                div()
                                    .id("pop-tab-x")
                                    .text_color(theme::text_muted())
                                    .hover(|s| s.text_color(theme::text_bright()))
                                    .cursor_pointer()
                                    .on_click(|_, window, _| window.remove_window())
                                    .child("x"),
                            ),
                    )
                    .child(tab_actions),
            )
            // Scrollable dark canvas + draggable scrollbar track
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("popout-scroll")
                            .track_scroll(&self.scroll_handle)
                            .flex_1()
                            .min_h_0()
                            .h_full()
                            .p_2p5()
                            .overflow_y_scroll()
                            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                                let dy: f32 = event.delta.pixel_delta(px(16.0)).y.into();
                                if dy > 0.0 && this.follow_live {
                                    this.follow_live = false;
                                    cx.notify();
                                }
                            }))
                            .child(body),
                    )
                    .child(
                        div()
                            .id("popout-sb-track")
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
                                    this.dragging_sb = true;
                                    let y: f32 = event.position.y.into();
                                    this.scroll_to_track_y(y, track_top, track_h);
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
                                        if self.dragging_sb { theme::accent() } else { theme::border_strong() }
                                    } else {
                                        theme::bg_chrome()
                                    }),
                            ),
                    ),
            )
    }
}
