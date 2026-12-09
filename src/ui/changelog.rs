use std::sync::OnceLock;

/// Embedded single-source changelog parsed once on first access with zero runtime I/O.
const EMBEDDED_CHANGELOG: &str = include_str!("../../CHANGELOG.md");
static PARSED_CHANGELOG: OnceLock<Vec<ChangelogRelease>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangelogCategory {
    Added,
    Improved,
    Fixed,
    Changed,
}

impl ChangelogCategory {
    pub fn chip_label(self) -> &'static str {
        match self {
            Self::Added => "ADDED",
            Self::Improved => "IMPROVED",
            Self::Fixed => "FIXED",
            Self::Changed => "CHANGED",
        }
    }

    fn from_heading(heading: &str) -> Self {
        let lower = heading.trim().to_ascii_lowercase();
        match lower.as_str() {
            "added" | "features" | "new" => Self::Added,
            "improved" | "improvements" | "enhanced" | "performance" => Self::Improved,
            "fixed" | "fixes" | "bugfixes" | "bug fixes" => Self::Fixed,
            _ => Self::Changed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogEntry {
    pub category: ChangelogCategory,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogRelease {
    pub version: String,
    pub date: Option<String>,
    pub entries: Vec<ChangelogEntry>,
}

/// Return cached parsed releases from the compile-time embedded `CHANGELOG.md`.
pub fn embedded_changelog() -> &'static [ChangelogRelease] {
    PARSED_CHANGELOG
        .get_or_init(|| parse_changelog(EMBEDDED_CHANGELOG))
        .as_slice()
}

fn parse_release_heading(raw_heading: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw_heading.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_open) = trimmed.strip_prefix('[') {
        if let Some(close_idx) = after_open.find(']') {
            let ver = after_open[..close_idx].trim();
            if ver.is_empty() {
                return None;
            }
            let rest = after_open[close_idx + 1..]
                .trim()
                .trim_start_matches(['-', '–', '—', ':'])
                .trim();
            let date = if rest.is_empty() {
                None
            } else {
                Some(rest.to_string())
            };
            return Some((ver.to_string(), date));
        }
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let ver = parts.next()?.trim();
    if ver.is_empty() {
        return None;
    }
    let date = parts
        .next()
        .map(|s| s.trim().trim_start_matches(['-', '–', '—', ':']).trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((ver.to_string(), date))
}

fn clean_bullet_markdown(raw: &str) -> String {
    let without_bold = raw.replace("**", "");
    let mut out = String::with_capacity(without_bold.len());
    for ch in without_bold.chars() {
        if ch != '`' {
            out.push(ch);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pure, panic-safe Keep-a-Changelog parser handling CRLF/LF, missing dates, unknown sections, and Unicode.
pub fn parse_changelog(raw: &str) -> Vec<ChangelogRelease> {
    let mut releases: Vec<ChangelogRelease> = Vec::new();
    let mut current_release: Option<ChangelogRelease> = None;
    let mut current_category = ChangelogCategory::Changed;

    let flush_current =
        |rel_opt: &mut Option<ChangelogRelease>, out: &mut Vec<ChangelogRelease>| {
            if let Some(rel) = rel_opt.take() {
                out.push(rel);
            }
        };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(heading) = trimmed.strip_prefix("## ") {
            flush_current(&mut current_release, &mut releases);
            if let Some((version, date)) = parse_release_heading(heading) {
                current_release = Some(ChangelogRelease {
                    version,
                    date,
                    entries: Vec::new(),
                });
                current_category = ChangelogCategory::Changed;
            }
            continue;
        }

        if let Some(sub_heading) = trimmed.strip_prefix("### ") {
            if current_release.is_some() {
                current_category = ChangelogCategory::from_heading(sub_heading);
            }
            continue;
        }

        if let Some(bullet_body) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            if let Some(ref mut rel) = current_release {
                let cleaned = clean_bullet_markdown(bullet_body);
                if !cleaned.is_empty() {
                    rel.entries.push(ChangelogEntry {
                        category: current_category,
                        text: cleaned,
                    });
                }
            }
            continue;
        }

        // Wrapped continuation line appended onto the previous bullet entry inside a release.
        if (line.starts_with("  ") || line.starts_with('\t')) && !trimmed.starts_with('#') {
            if let Some(ref mut rel) = current_release {
                if let Some(last) = rel.entries.last_mut() {
                    let cont = clean_bullet_markdown(trimmed);
                    if !cont.is_empty() {
                        if !last.text.is_empty() {
                            last.text.push(' ');
                        }
                        last.text.push_str(&cont);
                    }
                }
            }
        }
    }

    flush_current(&mut current_release, &mut releases);
    releases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_changelog_crlf_dates_unknown_sections_and_unicode() {
        let sample = concat!(
            "# Changelog\r\n",
            "\r\n",
            "## [v1.3.1] - 2026-12-08\r\n",
            "### Added\r\n",
            "- **Audio Engine**: Exclusive WASAPI & CJK Zero-Tofu (夜間飛行)\r\n",
            "  with automatic device switching\r\n",
            "### Security\r\n",
            "* Hardened path checks\r\n",
            "\r\n",
            "## [v1.3.0]\r\n",
            "### EmptySection\r\n",
            "### Fixed\r\n",
            "- Fixed crash on Japanese track 日本語曲 title\r\n",
            "\r\n",
            "## []\r\n",
            "- Should not attach to malformed empty heading\r\n",
        );

        let releases = parse_changelog(sample);
        assert_eq!(releases.len(), 2);

        assert_eq!(releases[0].version, "v1.3.1");
        assert_eq!(releases[0].date.as_deref(), Some("2026-12-08"));
        assert_eq!(releases[0].entries.len(), 2);
        assert_eq!(releases[0].entries[0].category, ChangelogCategory::Added);
        assert_eq!(
            releases[0].entries[0].text,
            "Audio Engine: Exclusive WASAPI & CJK Zero-Tofu (夜間飛行) with automatic device switching"
        );
        assert_eq!(releases[0].entries[1].category, ChangelogCategory::Changed);
        assert_eq!(releases[0].entries[1].text, "Hardened path checks");

        assert_eq!(releases[1].version, "v1.3.0");
        assert_eq!(releases[1].date, None);
        assert_eq!(releases[1].entries.len(), 1);
        assert_eq!(releases[1].entries[0].category, ChangelogCategory::Fixed);
        assert!(releases[1].entries[0].text.contains("日本語曲"));
    }

    #[test]
    fn test_embedded_changelog_parses_non_empty() {
        let releases = embedded_changelog();
        assert!(!releases.is_empty(), "Embedded CHANGELOG.md must contain releases");
        assert!(
            releases.iter().all(|r| !r.version.is_empty() && !r.entries.is_empty()),
            "Every embedded changelog release must have a version and non-empty entries"
        );
        assert_eq!(releases[0].version, format!("v{}", env!("CARGO_PKG_VERSION")));
    }
}
