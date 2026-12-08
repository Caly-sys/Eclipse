use std::collections::HashSet;

const PROTECTED_COMMA_ARTISTS: &[&str] = &[
    "Crosby, Stills, Nash & Young",
    "Crosby, Stills & Nash",
    "Earth, Wind & Fire",
    "Peter, Bjorn and John",
    "Emerson, Lake & Palmer",
    "Blood, Sweat & Tears",
    "Tyler, The Creator",
];

fn collapse_spaces(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn starts_with_ascii_ci<'a>(haystack: &'a str, needle: &str) -> Option<&'a str> {
    if haystack.len() < needle.len() || !haystack.is_char_boundary(needle.len()) {
        return None;
    }
    let head = &haystack[..needle.len()];
    if head.eq_ignore_ascii_case(needle) {
        Some(head)
    } else {
        None
    }
}

fn match_protected_artist(rest: &str) -> Option<&str> {
    for &name in PROTECTED_COMMA_ARTISTS {
        if let Some(matched) = starts_with_ascii_ci(rest, name) {
            let after = &rest[matched.len()..];
            if after.is_empty()
                || after.starts_with(' ')
                || after.starts_with(',')
                || after.starts_with(';')
            {
                return Some(matched);
            }
        }
    }
    None
}

fn match_separator_len(rest: &str) -> Option<usize> {
    if rest.starts_with(';') {
        return Some(1);
    }
    if rest.starts_with(", ") {
        return Some(2);
    }
    for kw in [" featuring ", " feat. ", " feat ", " ft. ", " ft "] {
        if starts_with_ascii_ci(rest, kw).is_some() {
            return Some(kw.len());
        }
    }
    if rest.starts_with(" & ") {
        return Some(3);
    }
    if rest.starts_with(" x ") {
        return Some(3);
    }
    None
}

fn push_fragment(out: &mut Vec<String>, seen_lower: &mut HashSet<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        let key = trimmed.to_lowercase();
        if seen_lower.insert(key) {
            out.push(trimmed.to_string());
        }
    }
    current.clear();
}

/// Split collaboration artist strings into cleaned, case-insensitively deduplicated artist names.
///
/// Splits on `;`, `, `, ` feat. `, ` feat `, ` ft. `, ` ft `, ` featuring `, ` & `, and ` x `,
/// while preserving commas/ampersands inside known artist names (e.g. `25時、ナイトコードで。`,
/// `Tyler, The Creator`, `Earth, Wind & Fire`) and unspaced tokens (`HOYO-MiX`, `AT&T`).
pub fn split_and_normalize_artists(raw: &str) -> Vec<String> {
    let collapsed = collapse_spaces(raw);
    if collapsed.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen_lower = HashSet::new();
    let mut current = String::with_capacity(collapsed.len());
    let mut idx = 0usize;

    while idx < collapsed.len() {
        let rest = &collapsed[idx..];

        if current.is_empty() {
            if let Some(protected) = match_protected_artist(rest) {
                current.push_str(protected);
                idx += protected.len();
                continue;
            }
        }

        if let Some(sep_len) = match_separator_len(rest) {
            push_fragment(&mut out, &mut seen_lower, &mut current);
            idx += sep_len;
            while idx < collapsed.len() && collapsed[idx..].starts_with(' ') {
                idx += 1;
            }
            continue;
        }

        if let Some(ch) = rest.chars().next() {
            current.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }

    push_fragment(&mut out, &mut seen_lower, &mut current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_collaborations_and_preserve_unspaced_tokens() {
        assert_eq!(
            split_and_normalize_artists("揽佬SKAI ISYOURGOD, Artist A"),
            vec!["揽佬SKAI ISYOURGOD", "Artist A"]
        );
        assert_eq!(
            split_and_normalize_artists("Artist A feat. Artist B & Artist C x Artist D; Artist E"),
            vec!["Artist A", "Artist B", "Artist C", "Artist D", "Artist E"]
        );
        assert_eq!(
            split_and_normalize_artists("HOYO-MiX"),
            vec!["HOYO-MiX"]
        );
        assert_eq!(
            split_and_normalize_artists("AT&T FT.  kessoku   band "),
            vec!["AT&T", "kessoku band"]
        );
        assert_eq!(
            split_and_normalize_artists("Artist A, artist a; ARTIST A"),
            vec!["Artist A"]
        );
    }

    #[test]
    fn test_protected_comma_artist_names_not_split() {
        assert_eq!(
            split_and_normalize_artists("25時、ナイトコードで。"),
            vec!["25時、ナイトコードで。"]
        );
        assert_eq!(
            split_and_normalize_artists("Tyler, The Creator"),
            vec!["Tyler, The Creator"]
        );
        assert_eq!(
            split_and_normalize_artists("Earth, Wind & Fire"),
            vec!["Earth, Wind & Fire"]
        );
        assert_eq!(
            split_and_normalize_artists("Tyler, The Creator, Kali Uchis"),
            vec!["Tyler, The Creator", "Kali Uchis"]
        );
        assert_eq!(
            split_and_normalize_artists("A$AP Rocky feat. Tyler, The Creator"),
            vec!["A$AP Rocky", "Tyler, The Creator"]
        );
    }
}
