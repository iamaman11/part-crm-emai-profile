// SQLite lower() is ASCII-only. Express simple Unicode case pairs explicitly
// and quote GLOB metacharacters so operator-entered names remain literal.
pub(crate) fn literal_search_pattern(search: &str) -> String {
    if search.is_empty() {
        return "*".to_owned();
    }
    let mut pattern = String::from("*");
    for ch in search.chars() {
        match ch {
            '*' => pattern.push_str("[*]"),
            '?' => pattern.push_str("[?]"),
            '[' => pattern.push_str("[[]"),
            _ => {
                let mut lower = ch.to_lowercase();
                let mut upper = ch.to_uppercase();
                let pair = lower.next().zip(upper.next());
                if let Some((lo, hi)) = pair
                    && lo != hi
                    && lower.next().is_none()
                    && upper.next().is_none()
                {
                    pattern.extend(['[', lo, hi, ch, ']']);
                } else {
                    pattern.push(ch);
                }
            }
        }
    }
    pattern.push('*');
    pattern
}

#[cfg(test)]
mod tests {
    use super::literal_search_pattern;

    #[test]
    fn folds_cyrillic_in_both_directions_and_keeps_wildcards_literal() {
        assert_eq!(literal_search_pattern(""), "*");
        assert_eq!(literal_search_pattern("ёЯ?*["), "*[ёЁё][яЯЯ][?][*][[]*");
        assert_eq!(literal_search_pattern("п"), "*[пПп]*");
        assert_eq!(literal_search_pattern("П"), "*[пПП]*");
    }
}
