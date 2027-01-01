//! Font registry for managing available fonts.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use crate::bundled::BUNDLED_FONTS;
use crate::font::Font;
use crate::parser::parse_flf;

/// Registry of available fonts.
#[derive(Debug)]
pub struct FontRegistry {
    /// One slot per entry of `BUNDLED_FONTS`, parsed the first time it is asked for:
    /// a clock shows one font, so parsing all of them up front is wasted startup.
    bundled: Vec<OnceLock<Option<Font>>>,
    custom: HashMap<String, Font>,
}

impl FontRegistry {
    /// Create a new registry holding the bundled fonts.
    pub fn new() -> Self {
        Self {
            bundled: BUNDLED_FONTS.iter().map(|_| OnceLock::new()).collect(),
            custom: HashMap::new(),
        }
    }

    fn bundled(&self, name: &str) -> Option<&Font> {
        let index = BUNDLED_FONTS.iter().position(|(n, _)| *n == name)?;
        self.bundled[index]
            .get_or_init(|| parse_flf(name, BUNDLED_FONTS[index].1).ok())
            .as_ref()
    }

    /// Load custom fonts from a directory.
    pub fn load_custom_fonts(&mut self, fonts_dir: &Path) {
        if !fonts_dir.exists() {
            return;
        }

        let entries = match fs::read_dir(fonts_dir) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("Warning: Failed to read fonts directory: {e}");
                return;
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();

            if path.extension().is_some_and(|ext| ext == "flf")
                && let Some(stem) = path.file_stem()
            {
                let name = stem.to_string_lossy().to_string();

                // Skip if already loaded (bundled fonts take precedence)
                if self.custom.contains_key(&name) || BUNDLED_FONTS.iter().any(|(n, _)| *n == name)
                {
                    continue;
                }

                match fs::read_to_string(&path) {
                    Ok(content) => match parse_flf(&name, &content) {
                        Ok(font) => {
                            self.custom.insert(name, font);
                        }
                        Err(e) => {
                            eprintln!("Warning: Failed to parse font '{}': {e}", path.display());
                        }
                    },
                    Err(e) => {
                        eprintln!("Warning: Failed to read font '{}': {e}", path.display());
                    }
                }
            }
        }
    }

    /// Get a font by name, or the default font if not found.
    pub fn get_or_default(&self, name: &str) -> &Font {
        self.bundled(name)
            .or_else(|| self.custom.get(name))
            .or_else(|| self.bundled("Standard"))
            .expect("Standard font should always be available")
    }

    /// List all available font names.
    pub fn list_fonts(&self) -> Vec<&str> {
        let mut names: Vec<&str> = BUNDLED_FONTS
            .iter()
            .map(|(name, _)| *name)
            .chain(self.custom.keys().map(String::as_str))
            .collect();
        names.sort();
        names
    }
}

impl Default for FontRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_font_parses_and_renders_a_clock() {
        let registry = FontRegistry::new();
        assert_eq!(registry.list_fonts().len(), BUNDLED_FONTS.len());

        for (name, _) in BUNDLED_FONTS {
            let font = registry.get_or_default(name);
            // Not the fallback: the font asked for is the one that parsed.
            assert_eq!(font.name, *name);
            let lines = font.render_text("12:34:56 PM");
            assert_eq!(lines.len(), font.height, "{name}");
            assert!(lines.iter().any(|line| !line.trim().is_empty()), "{name}");
        }
    }

    /// Invariant the renderer relies on: every glyph of every bundled font is a
    /// rectangle `height` rows tall. The clock takes the text width from the first
    /// row and colours each cell by `column / width`, so a longer later row would
    /// index past it. Checked for all 40 fonts x 95 glyphs.
    #[test]
    fn every_bundled_glyph_is_a_rectangle() {
        let registry = FontRegistry::new();
        for (name, _) in BUNDLED_FONTS {
            let font = registry.get_or_default(name);
            for ch in (32u8..=126).map(char::from) {
                let rows = &font.chars[&ch];
                assert_eq!(rows.len(), font.height, "{name} {ch:?}");
                let width = rows[0].chars().count();
                assert!(
                    rows.iter().all(|row| row.chars().count() == width),
                    "{name} {ch:?}"
                );
            }
        }
    }

    /// `render_text` and `char_width` must agree on how wide each character is,
    /// including characters the font lacks: the colon-blink mask is built from
    /// `char_width` and applied to the columns `render_text` produced.
    #[test]
    fn rendered_width_is_the_sum_of_char_widths() {
        let registry = FontRegistry::new();
        let texts = [
            "12:34:56 PM",
            "0F:3B:5E",
            "TODAY",
            "?",
            "-1700000000",
            "",
            "\u{e9}:\u{d55c}:1",
        ];
        for (name, _) in BUNDLED_FONTS {
            let font = registry.get_or_default(name);
            for text in texts {
                let expected: usize = text.chars().map(|ch| font.char_width(ch)).sum();
                for row in font.render_text(text) {
                    assert_eq!(row.chars().count(), expected, "{name} {text:?}");
                }
            }
        }
    }
}
