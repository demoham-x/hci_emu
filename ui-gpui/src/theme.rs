//! RSCode-inspired ultra-clean matte charcoal palette.

use gpui::{rgb, rgba, Rgba};

pub fn bg_root() -> Rgba { rgb(0x141414) }
pub fn bg_chrome() -> Rgba { rgb(0x181818) }
pub fn bg_sidebar() -> Rgba { rgb(0x181818) }
pub fn bg_editor() -> Rgba { rgb(0x141414) }
pub fn bg_card() -> Rgba { rgb(0x1c1c1c) }
pub fn bg_hover() -> Rgba { rgb(0x252525) }
pub fn bg_input() -> Rgba { rgb(0x1c1c1c) }
pub fn bg_backdrop() -> Rgba { rgba(0x000000aa) }
pub fn border() -> Rgba { rgb(0x272727) }
pub fn border_strong() -> Rgba { rgb(0x363636) }

pub fn text_primary() -> Rgba { rgb(0xd4d4d4) }
pub fn text_bright() -> Rgba { rgb(0xf0f0f0) }
pub fn text_muted() -> Rgba { rgb(0x7c7c7c) }

pub fn brand() -> Rgba { rgb(0xe06c3a) }
pub fn accent() -> Rgba { rgb(0x3b82f6) }
pub fn accent_hover() -> Rgba { rgb(0x2563eb) }
pub fn accent_dim() -> Rgba { rgba(0x3b82f622) }

pub fn success() -> Rgba { rgb(0x3fb950) }
pub fn success_dim() -> Rgba { rgba(0x3fb95022) }

pub fn warning() -> Rgba { rgb(0xd29922) }
pub fn purple() -> Rgba { rgb(0xc678dd) }
pub fn cyan() -> Rgba { rgb(0x56b6c2) }

pub fn danger() -> Rgba { rgb(0xe5534b) }
pub fn danger_dim() -> Rgba { rgba(0xe5534b22) }
