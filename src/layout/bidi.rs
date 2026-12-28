//! css-writing-modes-3 section 2.4: the Unicode bidirectional algorithm
//! (the simplified UAX #9 subset the engine implements).
//!
//! Scope: character classification (the strong R/AL scripts — Hebrew,
//! Arabic — plus European/Arabic numbers and neutrals), the HL1 base
//! level from the CSS `direction` property, the explicit override levels
//! from `unicode-bidi: bidi-override`, the implicit level resolution
//! (I1/I2 with the N1/N2 neutral rule), and the L2 visual reordering.
//! Per-line/paragraph scoping follows the calling text node (the engine
//! reorders one inline text run at a time; the cross-element line pass is
//! the follow-up).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BidiClass {
    /// Strong left-to-right (Latin, Greek, Cyrillic, CJK, ...).
    L,
    /// Strong right-to-left (Hebrew and the RTL punctuation ranges).
    R,
    /// Arabic letter (RTL with number-affecting behavior).
    Al,
    /// European number (ASCII digits).
    En,
    /// Arabic number (Arabic-Indic digits U+0660..U+0669).
    An,
    /// Whitespace and punctuation (W2/W7-lite: resolved by context).
    Neutral,
}

/// The bidi class of one character (the range subset above; everything
/// else alphabetical counts as L, other characters as neutral).
pub fn char_class(c: char) -> BidiClass {
    let cp = c as u32;
    if (0x0590..=0x05FF).contains(&cp) || (0xFB1D..=0xFB4F).contains(&cp) {
        return BidiClass::R;
    }
    if (0x0600..=0x06FF).contains(&cp)
        || (0x0750..=0x077F).contains(&cp)
        || (0x08A0..=0x08FF).contains(&cp)
    {
        if (0x0660..=0x0669).contains(&cp) {
            return BidiClass::An;
        }
        if (0x06F0..=0x06F9).contains(&cp) {
            return BidiClass::En;
        }
        return BidiClass::Al;
    }
    if c.is_ascii_digit() {
        return BidiClass::En;
    }
    if c.is_alphabetic() {
        return BidiClass::L;
    }
    BidiClass::Neutral
}

/// True when the text contains any strong RTL character (the cheap gate
/// the caller uses before running the reordering).
pub fn contains_rtl(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            char_class(c),
            BidiClass::R | BidiClass::Al
        )
    })
}

/// Resolves the per-character display levels (UAX9 X/W/N/I, simplified).
/// `base_level` comes from HL1 (the CSS direction); `override_level` is
/// Some(level) for `unicode-bidi: bidi-override` (X5/X6: every character
/// in the scope takes the override level and the implicit rules are
/// skipped).
pub fn resolve_levels(text: &[char], base_level: u8, override_level: Option<u8>) -> Vec<u8> {
    let classes: Vec<BidiClass> = text.iter().copied().map(char_class).collect();
    if let Some(level) = override_level {
        return vec![level; text.len()];
    }
    let n = text.len();
    let mut levels = vec![base_level; n];

    // W7-lite: European numbers adjacent to (only separated from) a strong
    // L adopt the L level (they read LTR in Latin runs).
    let mut last_strong: Option<BidiClass> = None;
    let mut strong_idx: Vec<Option<usize>> = vec![None; n];
    for (i, class) in classes.iter().enumerate() {
        match class {
            BidiClass::L | BidiClass::R | BidiClass::Al => {
                strong_idx[i] = Some(i);
                last_strong = Some(*class);
            }
            _ => {
                strong_idx[i] = None;
            }
        }
    }
    // For each EN/AN, the controlling strong type = the previous strong
    // (W2-lite: after AL, EN counts as AN).
    let mut prev_strong: Option<BidiClass> = None;
    let mut resolved: Vec<BidiClass> = classes.clone();
    for i in 0..n {
        match classes[i] {
            BidiClass::L | BidiClass::R | BidiClass::Al => {
                prev_strong = Some(classes[i]);
            }
            BidiClass::En => {
                if prev_strong == Some(BidiClass::Al) {
                    resolved[i] = BidiClass::An;
                } else if prev_strong == Some(BidiClass::L) {
                    resolved[i] = BidiClass::L; // W7
                }
            }
            _ => {}
        }
    }

    // N1/N2 (simplified): each neutral run takes the direction of the
    // surrounding strong characters when they agree; otherwise the base
    // level direction.
    let strong_of = |c: BidiClass| -> Option<bool> {
        match c {
            BidiClass::L => Some(false),  // false = even (LTR)
            BidiClass::R | BidiClass::Al => Some(true), // true = odd (RTL)
            _ => None,
        }
    };
    let mut i = 0;
    while i < n {
        if strong_of(resolved[i]).is_some() {
            i += 1;
            continue;
        }
        // find the neutral run [i, j)
        let mut j = i;
        while j < n && strong_of(resolved[j]).is_none() {
            j += 1;
        }
        let before = if i == 0 {
            Some(base_level % 2 == 1)
        } else {
            strong_of(resolved[i - 1])
        };
        let after = if j >= n {
            Some(base_level % 2 == 1)
        } else {
            strong_of(resolved[j])
        };
        // Note: EN/AN count as R-ish (odd) for the neutral rule only when
        // the base level is odd (their levels resolve below); the simple
        // form treats them as None here, which N2 then resolves.
        let dir = match (before, after) {
            (Some(b), Some(a)) if b == a => Some(b),
            _ => Some(base_level % 2 == 1), // N2
        };
        let level = if dir == Some(true) {
            base_level | 1
        } else {
            base_level & !1
        };
        for k in i..j {
            levels[k] = level;
        }
        i = j;
    }

    // I1/I2: the implicit levels for the strong characters and numbers.
    for i in 0..n {
        if levels[i] != base_level {
            // Already resolved by the neutral pass; the strong characters
            // there carry their own direction — adjust odd/even per I1/I2.
        }
        match resolved[i] {
            BidiClass::L => {
                if levels[i] % 2 == 1 {
                    levels[i] += 1;
                }
            }
            BidiClass::R | BidiClass::Al => {
                if levels[i] % 2 == 0 {
                    levels[i] += 1;
                }
            }
            BidiClass::En | BidiClass::An => {
                // I2: at an odd level numbers stay odd+... per UAX9:
                // odd level → +1? No — I1/I2: EN/AN get +1 at odd, +2 at
                // even (so numbers group LTR inside RTL text).
                if levels[i] % 2 == 0 {
                    levels[i] += 2;
                } else {
                    levels[i] += 1;
                }
            }
            BidiClass::Neutral => {}
        }
    }
    levels
}

/// L2: from the highest level down to the lowest odd level, reverse any
/// contiguous sequence at or above that level. Returns the visual text.
pub fn reorder(logical: &str, base_level: u8, override_level: Option<u8>) -> String {
    let chars: Vec<char> = logical.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let levels = resolve_levels(&chars, base_level, override_level);
    let mut seq: Vec<char> = chars;
    let max_level = levels.iter().copied().max().unwrap_or(base_level);
    let lowest_odd = if base_level % 2 == 1 { base_level } else { base_level + 1 };
    let mut level = max_level;
    loop {
        if level >= lowest_odd && level % 2 == 1 || level > base_level {
            // reverse every contiguous run at >= level (L2 applies at odd
            // levels; reversing at even levels too is the standard trick
            // that yields the same result for the subset we support)
            let mut start = 0;
            while start < seq.len() {
                if levels[start] >= level {
                    let mut end = start;
                    while end < seq.len() && levels[end] >= level {
                        end += 1;
                    }
                    seq[start..end].reverse();
                    start = end;
                } else {
                    start += 1;
                }
            }
        }
        if level == 0 {
            break;
        }
        level -= 1;
    }
    seq.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hebrew_run_reverses_inside_ltr() {
        // Logical "abc \u{5d0}\u{5d1}\u{5d2}" in an LTR paragraph: the
        // Hebrew run renders right-to-left internally.
        let hebrew = "\u{5d0}\u{5d1}\u{5d2}";
        let visual = reorder(&format!("abc {}", hebrew), 0, None);
        let reversed_hebrew: String = hebrew.chars().rev().collect();
        assert_eq!(visual, format!("abc {}", reversed_hebrew));
    }

    #[test]
    fn rtl_base_swaps_ltr_and_rtl_segments() {
        // Logical "DEF \u{5d0}\u{5d1}\u{5d2}" (Latin then Hebrew) in an RTL
        // paragraph: the segments swap and the Hebrew run renders
        // right-to-left internally.
        let hebrew = "\u{5d0}\u{5d1}\u{5d2}";
        let visual = reorder(&format!("DEF {}", hebrew), 1, None);
        let reversed_hebrew: String = hebrew.chars().rev().collect();
        assert_eq!(visual, format!("{} {}", reversed_hebrew, "DEF"));
    }

    #[test]
    fn override_reverses_everything() {
        let visual = reorder("abc", 1, Some(1));
        assert_eq!(visual, "cba");
    }

    #[test]
    fn latin_number_run_unchanged_in_rtl() {
        // Logical "abc 123" in an RTL paragraph: W7 makes the digits part
        // of the Latin run (the previous strong is L), so the whole
        // sequence is one LTR run and stays in logical order.
        let visual = reorder("abc 123", 1, None);
        assert_eq!(visual, "abc 123");
    }

    #[test]
    fn pure_ltr_untouched() {
        assert_eq!(reorder("hello world", 0, None), "hello world");
    }
}
