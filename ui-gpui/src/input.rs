//! Reusable native GPUI TextInput component (focusable, keyboard editing,
//! clipboard paste, clear shortcuts, Enter submit).

use crate::theme;
use gpui::*;

pub struct TextInput {
    focus_handle: FocusHandle,
    value: String,
    placeholder: String,
    on_submit: Option<Box<dyn Fn(&str, &mut Window, &mut App) + 'static>>,
}

impl TextInput {
    pub fn new(
        placeholder: impl Into<String>,
        initial: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            value: initial.into(),
            placeholder: placeholder.into(),
            on_submit: None,
        }
    }

    pub fn with_submit(
        mut self,
        cb: impl Fn(&str, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_submit = Some(Box::new(cb));
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, val: impl Into<String>, cx: &mut Context<Self>) {
        self.value = val.into();
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control || ks.modifiers.platform;

        if ctrl {
            match ks.key.as_str() {
                "v" | "V" => {
                    if let Some(item) = cx.read_from_clipboard() {
                        if let Some(text) = item.text() {
                            let clean = text.replace(['\r', '\n'], "");
                            self.value.push_str(&clean);
                            cx.notify();
                        }
                    }
                    return;
                }
                "u" | "U" | "a" | "A" => {
                    if ks.key.eq_ignore_ascii_case("u") {
                        self.value.clear();
                        cx.notify();
                    }
                    return;
                }
                "c" | "C" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                    return;
                }
                _ => return,
            }
        }

        match ks.key.as_str() {
            "backspace" => {
                self.value.pop();
                cx.notify();
            }
            "delete" => {
                self.value.clear();
                cx.notify();
            }
            "enter" => {
                if let Some(ref cb) = self.on_submit {
                    let val = self.value.clone();
                    cb(&val, window, cx);
                }
            }
            "space" => {
                self.value.push(' ');
                cx.notify();
            }
            _ => {
                if let Some(ref ch) = ks.key_char {
                    if !ch.chars().any(|c| c.is_control()) {
                        self.value.push_str(ch);
                        cx.notify();
                    }
                } else if ks.key.len() == 1 {
                    let c = ks.key.chars().next().unwrap();
                    if !c.is_control() {
                        let out = if ks.modifiers.shift {
                            c.to_ascii_uppercase()
                        } else {
                            c
                        };
                        self.value.push(out);
                        cx.notify();
                    }
                }
            }
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let is_empty = self.value.is_empty();

        let display_text = if is_empty && !focused {
            self.placeholder.clone()
        } else if focused {
            format!("{}|", self.value)
        } else {
            self.value.clone()
        };

        div()
            .track_focus(&self.focus_handle)
            .key_context("TextInput")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .h(px(28.0))
            .w_full()
            .px_2()
            .rounded_md()
            .bg(theme::bg_input())
            .border_1()
            .border_color(if focused { theme::accent() } else { theme::border() })
            .flex()
            .items_center()
            .overflow_hidden()
            .cursor_text()
            .text_xs()
            .text_color(if is_empty && !focused {
                theme::text_muted()
            } else {
                theme::text_bright()
            })
            .child(display_text)
    }
}
