use eframe::egui::{Color32, Frame, Stroke};

pub const WINDOW: Color32 = Color32::from_rgb(0x1f, 0x21, 0x23);
pub const BACKGROUND: Color32 = Color32::from_rgb(0x17, 0x1b, 0x1a);
pub const CARD: Color32 = Color32::from_rgb(0x21, 0x24, 0x26);
pub const SELECTED: Color32 = Color32::from_rgb(0x2a, 0x2d, 0x30);
pub const BORDER: Color32 = Color32::from_rgb(0x2c, 0x30, 0x31);
pub const TEXT: Color32 = Color32::from_rgb(0xe4, 0xe6, 0xe7);
pub const STATUS_COLOR: Color32 = Color32::from_rgb(0x7d, 0x83, 0x87);
pub const ACCENT: Color32 = Color32::from_rgb(0x5f, 0xd3, 0x8d);
pub const FOLDER: Color32 = Color32::from_rgb(0x6c, 0xa8, 0xe8);
pub const CLAUDE: Color32 = Color32::from_rgb(0xe8, 0x87, 0x5b);
pub const ERROR: Color32 = Color32::from_rgb(0xe5, 0x5b, 0x5b);
pub const WARNING: Color32 = Color32::from_rgb(0xe5, 0xc0, 0x7b);

pub fn card_frame() -> Frame {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8)
}
