//! Animation rendering modules.

use ratatui::{Frame, style::Color};

pub mod matrix;
pub mod reactive;
pub mod sakura;
pub mod stateless;
pub mod weather;

/// What an animation draws in one terminal cell: a glyph and its colour, or
/// nothing, which blanks the cell.
pub type Cell = Option<(char, Color)>;

/// Draw `cell(x, y)` into every cell of the frame.
pub fn fill(frame: &mut Frame, mut cell: impl FnMut(u16, u16) -> Cell) {
    let buf = frame.buffer_mut();
    let width = usize::from(buf.area.width.max(1));
    // Row by row over the cells themselves: `buf[(x, y)]` re-checks the bounds and
    // recomputes the offset for every cell.
    for (y, row) in buf.content.chunks_mut(width).enumerate() {
        for (x, target) in row.iter_mut().enumerate() {
            match cell(x as u16, y as u16) {
                Some((ch, color)) => {
                    target.set_char(ch).set_fg(color);
                }
                // A fresh frame is already blank, and looking is cheaper than writing.
                None if target.symbol() == " " => {}
                None => {
                    target.set_char(' ');
                }
            }
        }
    }
}
