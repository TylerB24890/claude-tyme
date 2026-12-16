use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};

const MENLO: &str = "/System/Library/Fonts/Menlo.ttc";
const SF: &str = "/System/Library/Fonts/SFNS.ttf";
const SF_ITALIC_FILE: &str = "/System/Library/Fonts/SFNSItalic.ttf";
pub const SF_ITALIC: &str = "sf-italic";
const FACES: [(&str, u32); 4] = [
    ("menlo", 0),
    ("menlo-bold", 1),
    ("menlo-italic", 2),
    ("menlo-bold-italic", 3),
];

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Monospace].clone();
    let menlo = std::fs::read(MENLO).ok().map(Arc::new);

    for (name, index) in FACES {
        let mut family = fallback.clone();
        if let Some(bytes) = &menlo {
            let data = FontData::from_blob(bytes.clone(), index);
            fonts.font_data.insert(name.to_owned(), Arc::new(data));
            family.insert(0, name.to_owned());
        }
        let key = if index == 0 {
            FontFamily::Monospace
        } else {
            FontFamily::Name(name.into())
        };
        fonts.families.insert(key, family);
    }
    if let Ok(bytes) = std::fs::read(SF) {
        fonts
            .font_data
            .insert("sf".to_owned(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "sf".to_owned());
        }
    }
    let mut italic = fonts.families[&FontFamily::Proportional].clone();
    if let Ok(bytes) = std::fs::read(SF_ITALIC_FILE) {
        fonts
            .font_data
            .insert(SF_ITALIC.to_owned(), Arc::new(FontData::from_owned(bytes)));
        italic.insert(0, SF_ITALIC.to_owned());
    }
    fonts
        .families
        .insert(FontFamily::Name(SF_ITALIC.into()), italic);
    ctx.set_fonts(fonts);
}

pub struct TermFonts {
    pub regular: FontId,
    pub bold: FontId,
    pub italic: FontId,
    pub bold_italic: FontId,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl TermFonts {
    pub fn measure(ctx: &egui::Context, size: f32) -> TermFonts {
        let regular = FontId::monospace(size);
        let named = |name: &str| FontId::new(size, FontFamily::Name(name.into()));
        let (cell_width, cell_height) =
            ctx.fonts_mut(|f| (f.glyph_width(&regular, 'M'), f.row_height(&regular)));
        TermFonts {
            bold: named(FACES[1].0),
            italic: named(FACES[2].0),
            bold_italic: named(FACES[3].0),
            regular,
            cell_width,
            cell_height,
        }
    }
}
