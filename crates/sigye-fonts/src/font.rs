//! Font struct and rendering functionality.

use std::collections::HashMap;

/// A FIGlet font containing character definitions.
#[derive(Debug, Clone)]
pub struct Font {
    /// Font name.
    pub name: String,
    /// Height in lines.
    pub height: usize,
    /// Character definitions.
    pub chars: HashMap<char, Vec<String>>,
}

impl Font {
    /// The rows for `ch`, or for a space if the font has no such character.
    fn glyph(&self, ch: char) -> Option<&Vec<String>> {
        self.chars.get(&ch).or_else(|| self.chars.get(&' '))
    }

    /// Render text using this font.
    ///
    /// Returns a vector of strings, one for each line of the output.
    pub fn render_text(&self, text: &str) -> Vec<String> {
        let mut lines: Vec<String> = vec![String::new(); self.height];
        for glyph in text.chars().filter_map(|ch| self.glyph(ch)) {
            for (line, row) in lines.iter_mut().zip(glyph) {
                line.push_str(row);
            }
        }
        lines
    }

    /// Get the width of a character as `render_text` draws it.
    pub fn char_width(&self, ch: char) -> usize {
        self.glyph(ch)
            .and_then(|rows| rows.first())
            .map_or(0, |row| row.chars().count())
    }
}
