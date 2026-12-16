pub(crate) struct LiteralSearch {
    pub(crate) pattern: String,
    pub(crate) letters: String,
}

// SQLite lower() is ASCII-only. Keep the original character when its
// simple upper/lower pair does not contain it (e.g. final sigma).
fn alternatives(ch: char) -> String {
    let mut lower = ch.to_lowercase();
    let mut upper = ch.to_uppercase();
    if let Some((lo, hi)) = lower.next().zip(upper.next())
        && lo != hi
        && lower.next().is_none()
        && upper.next().is_none()
    {
        return [lo, hi, ch].into_iter().collect();
    }
    ch.to_string()
}

// D1 caps GLOB at 50 UTF-8 bytes, including both wildcards. For longer
// queries, prefilter with whole tokens and verify every character at
// the same candidate offset in SQL, before pagination.
pub(crate) fn literal_search_pattern(search: &str) -> Result<LiteralSearch, serde_json::Error> {
    const MAX_PATTERN_BYTES: usize = 50;
    let mut pattern = String::from("*");
    let mut letters = String::new();
    for ch in search.chars() {
        let token = alternatives(ch);
        let bracket = token.len() != ch.len_utf8() || matches!(ch, '*' | '?' | '[');
        let token_bytes = token.len() + if bracket { 2 } else { 0 };
        if pattern.len() + token_bytes + 1 > MAX_PATTERN_BYTES {
            letters = serde_json::to_string(&search.chars().map(alternatives).collect::<Vec<_>>())?;
            break;
        }
        if bracket {
            pattern.push('[');
            pattern.push_str(&token);
            pattern.push(']');
        } else {
            pattern.push(ch);
        }
    }
    if !search.is_empty() {
        pattern.push('*');
    }
    Ok(LiteralSearch { pattern, letters })
}

#[cfg(test)]
mod tests {
    use super::literal_search_pattern;

    #[test]
    fn folds_cyrillic_in_both_directions_and_keeps_wildcards_literal() -> serde_json::Result<()> {
        for (text, expected) in [
            ("", "*"),
            ("ёЯ?*[", "*[ёЁё][яЯЯ][?][*][[]*"),
            ("п", "*[пПп]*"),
            ("П", "*[пПП]*"),
        ] {
            let result = literal_search_pattern(text)?;
            assert_eq!(result.pattern, expected);
            assert!(result.letters.is_empty());
        }
        Ok(())
    }

    #[test]
    fn d1_limit_counts_expanded_bytes_and_never_drops_the_suffix() -> serde_json::Result<()> {
        let exact = literal_search_pattern(&"я".repeat(6))?;
        assert_eq!(exact.pattern.len(), 50);
        assert!(exact.letters.is_empty());
        for text in [
            "яяяяяя?",
            "QA870-UI-665-1216_50% Минск",
            &"Л".repeat(80),
            &"a".repeat(200),
        ] {
            let result = literal_search_pattern(text)?;
            assert!(result.pattern.len() <= 50);
            assert!(result.pattern.ends_with('*'));
            let letters: Vec<String> = serde_json::from_str(&result.letters)?;
            assert_eq!(letters.len(), text.chars().count());
            assert!(
                letters
                    .iter()
                    .zip(text.chars())
                    .all(|(choices, ch)| choices.contains(ch))
            );
        }
        Ok(())
    }
}
