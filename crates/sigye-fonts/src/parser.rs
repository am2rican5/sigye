//! FIGlet font file (.flf) and TheLetterFont (.tlf) parser.

use std::collections::HashMap;

use crate::font::Font;

/// Supported font format signatures.
const FLF_SIGNATURE: &str = "flf2a";
const TLF_SIGNATURE: &str = "tlf2a";

/// Parse error types.
#[derive(Debug)]
pub enum ParseError {
    InvalidHeader(String),
    InvalidCharacter(String),
    UnexpectedEndOfFile,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::InvalidHeader(msg) => write!(f, "Invalid header: {msg}"),
            ParseError::InvalidCharacter(msg) => write!(f, "Invalid character: {msg}"),
            ParseError::UnexpectedEndOfFile => write!(f, "Unexpected end of file"),
        }
    }
}

impl std::error::Error for ParseError {}

/// FLF file header information.
#[derive(Debug)]
struct FlfHeader {
    hardblank: char,
    height: usize,
    _baseline: usize,
    _max_length: usize,
    _old_layout: i32,
    comment_lines: usize,
}

/// Parse an FLF font file from string content.
pub fn parse_flf(name: &str, content: &str) -> Result<Font, ParseError> {
    let mut lines = content.lines();

    // Parse header
    let header_line = lines.next().ok_or(ParseError::UnexpectedEndOfFile)?;
    let header = parse_header(header_line)?;

    // Skip comment lines. `take` stops at the end of the file, whatever the header claims.
    lines.by_ref().take(header.comment_lines).for_each(drop);

    // Parse characters
    let mut chars: HashMap<char, Vec<String>> = HashMap::new();

    // Standard ASCII characters start at 32 (space) and go to 126 (~)
    for ascii_code in 32u8..=126 {
        let char_lines = parse_character(&mut lines, header.height, header.hardblank)?;
        chars.insert(ascii_code as char, char_lines);
    }

    Ok(Font {
        name: name.to_string(),
        height: header.height,
        chars,
    })
}

/// Parse the FLF/TLF header line.
fn parse_header(line: &str) -> Result<FlfHeader, ParseError> {
    // Format: flf2a[hardblank] height baseline max_length old_layout comment_lines ...
    // Or:     tlf2a[hardblank] height baseline max_length old_layout comment_lines ...
    let signature_len = if line.starts_with(FLF_SIGNATURE) {
        FLF_SIGNATURE.len()
    } else if line.starts_with(TLF_SIGNATURE) {
        TLF_SIGNATURE.len()
    } else {
        return Err(ParseError::InvalidHeader(
            "Missing flf2a or tlf2a signature".to_string(),
        ));
    };

    // The hardblank may be any character, so step over it rather than over one byte.
    let mut rest = line[signature_len..].chars();
    let hardblank = rest
        .next()
        .ok_or_else(|| ParseError::InvalidHeader("Missing hardblank character".to_string()))?;

    let parts: Vec<&str> = rest.as_str().split_whitespace().collect();
    if parts.len() < 5 {
        return Err(ParseError::InvalidHeader(
            "Not enough header fields".to_string(),
        ));
    }

    let height = parts[0]
        .parse()
        .map_err(|_| ParseError::InvalidHeader("Invalid height".to_string()))?;
    let baseline = parts[1]
        .parse()
        .map_err(|_| ParseError::InvalidHeader("Invalid baseline".to_string()))?;
    let max_length = parts[2]
        .parse()
        .map_err(|_| ParseError::InvalidHeader("Invalid max_length".to_string()))?;
    let old_layout = parts[3]
        .parse()
        .map_err(|_| ParseError::InvalidHeader("Invalid old_layout".to_string()))?;
    let comment_lines = parts[4]
        .parse()
        .map_err(|_| ParseError::InvalidHeader("Invalid comment_lines".to_string()))?;

    Ok(FlfHeader {
        hardblank,
        height,
        _baseline: baseline,
        _max_length: max_length,
        _old_layout: old_layout,
        comment_lines,
    })
}

/// Parse a single character from the FLF file.
fn parse_character<'a>(
    lines: &mut impl Iterator<Item = &'a str>,
    height: usize,
    hardblank: char,
) -> Result<Vec<String>, ParseError> {
    // Not `with_capacity(height)`: the height is whatever the file's header claims.
    let mut char_lines = Vec::new();

    for _ in 0..height {
        let line = lines.next().ok_or(ParseError::UnexpectedEndOfFile)?;

        // The endmark is whatever character ends the line (usually `@`, doubled on a
        // glyph's last line); strip every trailing occurrence of it. TLF fonts may
        // have trailing whitespace after the endmark, so trim that first.
        let line = line.trim_end();
        let cleaned = match line.chars().next_back() {
            Some(endmark) => line.trim_end_matches(endmark),
            None => line,
        };

        // Replace hardblank with space
        let final_line = cleaned.replace(hardblank, " ");

        char_lines.push(final_line);
    }

    Ok(char_lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_flf_header() {
        let header = parse_header("flf2a$ 5 4 13 15 10 0 22415").unwrap();
        assert_eq!(header.hardblank, '$');
        assert_eq!(header.height, 5);
        assert_eq!(header.comment_lines, 10);
    }

    #[test]
    fn strips_whichever_endmark_the_glyph_uses() {
        let mut lines = ["@@ #", "@@ ##"].into_iter();
        assert_eq!(parse_character(&mut lines, 2, '$').unwrap(), ["@@ ", "@@ "]);

        let mut lines = [" $1@  ", " $1@@ "].into_iter();
        assert_eq!(parse_character(&mut lines, 2, '$').unwrap(), ["  1", "  1"]);
    }

    /// Regression property for the hard-coded `@` endmark: whichever character ends
    /// a glyph's rows is the endmark, for every printable ASCII endmark, doubled on
    /// the last row or not, with or without trailing whitespace.
    #[test]
    fn any_endmark_round_trips_the_glyph_rows() {
        let glyph = ["", " ", "#", "/\\_", "@ #", "$a$"];
        for endmark in (b'!'..=b'~').map(char::from) {
            let rows: Vec<&str> = glyph
                .iter()
                .copied()
                .filter(|r| !r.ends_with(endmark))
                .collect();
            for (last_marks, padding) in [(1, ""), (2, ""), (2, "  "), (1, "\t")] {
                let encoded: Vec<String> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        let marks = if i + 1 == rows.len() { last_marks } else { 1 };
                        format!("{row}{}{padding}", endmark.to_string().repeat(marks))
                    })
                    .collect();
                let mut lines = encoded.iter().map(String::as_str);
                let parsed = parse_character(&mut lines, rows.len(), '$').unwrap();
                let expected: Vec<String> = rows.iter().map(|r| r.replace('$', " ")).collect();
                assert_eq!(parsed, expected, "endmark {endmark:?}");
            }
        }
    }

    /// A font file is user input (`~/.config/sigye/fonts`), so the parser must
    /// return for anything: every truncation of a real font, and headers with a
    /// multi-byte hardblank or absurd sizes, give `Ok` or `Err`, never a panic,
    /// a hang or an allocation the size of the claimed height.
    #[test]
    fn parse_flf_is_total_on_malformed_input() {
        let (_, standard) = crate::BUNDLED_FONTS
            .iter()
            .find(|(name, _)| *name == "Standard")
            .unwrap();
        for (end, _) in standard.char_indices().step_by(7) {
            let _ = parse_flf("truncated", &standard[..end]);
        }

        let body = "@\n@@\n".repeat(95);
        for header in [
            "flf2a\u{20ac} 2 1 5 0 0",
            "flf2a\u{1f600} 2 1 5 0 0",
            "flf2a$ 18446744073709551615 1 5 0 0",
            "flf2a$ 1000000000000 1 5 0 0",
            "flf2a$ 2 1 5 0 18446744073709551615",
            "flf2a$ 0 0 0 0 0",
            "flf2a$ -1 1 5 0 0",
            "flf2a",
            "tlf2a",
            "",
        ] {
            let _ = parse_flf("header", &format!("{header}\n{body}"));
        }

        let font = parse_flf("euro", &format!("flf2a\u{20ac} 2 1 5 0 0\n{body}")).unwrap();
        assert_eq!(font.height, 2);
    }

    #[test]
    fn test_parse_tlf_header() {
        let header = parse_header("tlf2a$ 8 7 16 -1 4 0 0 0").unwrap();
        assert_eq!(header.hardblank, '$');
        assert_eq!(header.height, 8);
        assert_eq!(header.comment_lines, 4);
    }
}
