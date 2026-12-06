//! Bounded embedding inputs: one text becomes consecutive windows of at most a
//! model window each, so no input is ever rejected for its size.
//!
//! Windows are line-aligned, do not overlap and cover the text exactly: their
//! concatenation is the text. A window ends after the last paragraph break in
//! its second half, otherwise after its last line break; only a single line
//! longer than the window is cut inside, at a character boundary. The split
//! depends only on the text and the window, so identical text always produces
//! identical inputs.

/// Bytes per window when the provider reports no smaller limit. A token always
/// covers at least one byte, so a window of this many bytes fits any model with a
/// context of at least this many tokens (8192: the local model and the Broker's
/// default `max_input_bytes`).
pub const DEFAULT_WINDOW_BYTES: usize = 8192;

/// Tokens of a model window left for the provider's query/document prefix and
/// special tokens, which the reported window includes.
pub const PREFIX_RESERVE_TOKENS: usize = 64;

/// Bytes per window for a service reporting `max_input_bytes` (the most input
/// bytes in one request) and `max_input_tokens` (the model's window, prefix
/// included): at most [`DEFAULT_WINDOW_BYTES`]. A token covers at least one
/// byte, so a window of no more bytes than the tokens left after the prefix
/// reserve is never truncated by the model.
pub fn window_bytes(max_input_bytes: Option<usize>, max_input_tokens: Option<usize>) -> usize {
    let tokens = max_input_tokens.map(|tokens| tokens - PREFIX_RESERVE_TOKENS.min(tokens / 2));
    [Some(DEFAULT_WINDOW_BYTES), max_input_bytes, tokens]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(DEFAULT_WINDOW_BYTES)
        .max(1)
}

/// Split `text` into windows of at most `max_bytes` bytes (at least one window).
pub fn windows(text: &str, max_bytes: usize) -> Vec<&str> {
    let max_bytes = max_bytes.max(4);
    let mut result = Vec::with_capacity(text.len() / max_bytes + 1);
    let mut start = 0;
    while text.len() - start > max_bytes {
        let mut limit = start + max_bytes;
        while !text.is_char_boundary(limit) {
            limit -= 1;
        }
        let region = &text[start..limit];
        let half = max_bytes / 2;
        let cut = region
            .rmatch_indices("\n\n")
            .map(|(at, _)| at + 2)
            .find(|&at| at >= half)
            .or_else(|| region.rfind('\n').map(|at| at + 1).filter(|&at| at > 0))
            .unwrap_or(region.len());
        result.push(&text[start..start + cut]);
        start += cut;
    }
    result.push(&text[start..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fits_the_request_and_the_model_window_after_the_prefix() {
        assert_eq!(window_bytes(None, None), DEFAULT_WINDOW_BYTES);
        assert_eq!(window_bytes(Some(65_536), None), DEFAULT_WINDOW_BYTES);
        assert_eq!(window_bytes(Some(4096), None), 4096);
        assert_eq!(
            window_bytes(Some(8192), Some(2048)),
            2048 - PREFIX_RESERVE_TOKENS
        );
        assert_eq!(
            window_bytes(Some(8192), Some(8191)),
            DEFAULT_WINDOW_BYTES - 65
        );
        assert_eq!(window_bytes(Some(8192), Some(32_768)), DEFAULT_WINDOW_BYTES);
        assert_eq!(window_bytes(Some(1024), Some(2048)), 1024);
        assert_eq!(window_bytes(Some(8192), Some(100)), 50);
        assert_eq!(window_bytes(Some(8192), Some(1)), 1);
    }

    #[test]
    fn short_text_is_one_window() {
        assert_eq!(windows("fn a() {}\n", 64), vec!["fn a() {}\n"]);
        assert_eq!(windows("", 64), vec![""]);
    }

    #[test]
    fn windows_are_line_aligned_bounded_disjoint_and_cover_the_text() {
        let text = (0..400)
            .map(|i| format!("    let value_{i} = compute({i});\n"))
            .collect::<String>();
        let parts = windows(&text, 1000);
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), text, "no overlap, nothing missing");
        for part in &parts {
            assert!(part.len() <= 1000);
            assert!(part.ends_with('\n'), "each window ends at a line boundary");
        }
        assert_eq!(windows(&text, 1000), parts, "deterministic");
    }

    #[test]
    fn paragraph_breaks_are_preferred_in_the_second_half() {
        let first = "alpha line\n".repeat(30);
        let second = "beta line\n".repeat(30);
        let text = format!("{first}\n{second}");
        let parts = windows(&text, 500);
        assert_eq!(parts[0], format!("{first}\n"));
        assert_eq!(parts.concat(), text);
    }

    #[test]
    fn an_overlong_line_is_cut_at_character_boundaries() {
        let text = "é".repeat(1000);
        let parts = windows(&text, 101);
        assert_eq!(parts.concat(), text);
        assert!(
            parts
                .iter()
                .all(|part| part.len() <= 101 && !part.is_empty())
        );
    }
}
