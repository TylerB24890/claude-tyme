use eframe::egui::{Color32, CursorIcon, Frame, Margin, Response, Sense, Stroke, Ui};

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
pub const CHANGED_FOLDER: Color32 = Color32::from_rgb(0xa8, 0x93, 0x6a);

/// The vertical margin of a row in a scrolling list.
pub const ROW_MARGIN: i8 = 2;

pub fn card_frame() -> Frame {
    Frame::NONE
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8)
}

/// A clickable row as wide as its list.
pub fn row(
    ui: &mut Ui,
    fill: Color32,
    radius: u8,
    margin: Margin,
    sense: Sense,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    Frame::NONE
        .fill(fill)
        .corner_radius(radius)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        })
        .response
        .interact(sense)
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// The color for a syntax style named in `editor::grammar::STYLES`.
pub fn syntax(style: &str) -> Color32 {
    let (r, g, b) = match style {
        "comment" => (0x5c, 0x63, 0x70),
        "keyword" | "label" => (0xc6, 0x78, 0xdd),
        "string" | "markup.raw" => (0x98, 0xc3, 0x79),
        "function" | "constructor" | "markup.link" => (0x61, 0xaf, 0xef),
        "type" | "module" => (0xe5, 0xc0, 0x7b),
        "constant" | "number" | "attribute" => (0xd1, 0x9a, 0x66),
        "tag" | "property" | "variable.builtin" | "markup.heading" => (0xe0, 0x6c, 0x75),
        "operator" | "escape" => (0x56, 0xb6, 0xc2),
        _ => (0xab, 0xb2, 0xbf),
    };
    Color32::from_rgb(r, g, b)
}

pub const CODE: Color32 = Color32::from_rgb(0xab, 0xb2, 0xbf);
pub const CURRENT_LINE: Color32 = Color32::from_rgb(0x26, 0x29, 0x2c);
pub const FIND_MATCH: Color32 = Color32::from_rgb(0x51, 0x4a, 0x2a);
pub const DIFF_ADDED: Color32 = Color32::from_rgb(0x1f, 0x33, 0x27);
pub const DIFF_REMOVED: Color32 = Color32::from_rgb(0x3a, 0x22, 0x24);
pub const CONFLICT_CURRENT_MARKER: Color32 = Color32::from_rgb(0x2c, 0x72, 0x64);
pub const CONFLICT_CURRENT: Color32 = Color32::from_rgb(0x1f, 0x3e, 0x38);
pub const CONFLICT_BASE_MARKER: Color32 = Color32::from_rgb(0x3c, 0x3f, 0x41);
pub const CONFLICT_BASE: Color32 = Color32::from_rgb(0x26, 0x29, 0x2a);
pub const CONFLICT_INCOMING_MARKER: Color32 = Color32::from_rgb(0x2b, 0x60, 0x8c);
pub const CONFLICT_INCOMING: Color32 = Color32::from_rgb(0x1f, 0x37, 0x48);
