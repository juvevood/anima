//! Small, dependency-free locale helper shared by the UI and model prompts.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    Chinese,
    English,
}

impl Language {
    pub fn is_chinese(self) -> bool { matches!(self, Self::Chinese) }
}

/// Follow the process locale. Explicit configuration can be added later without
/// changing call sites. `C` and unset locales intentionally fall back to English.
pub fn current() -> Language {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter()
        .filter_map(|key| std::env::var(key).ok())
        .find_map(|value| {
            let value = value.to_ascii_lowercase();
            if value.starts_with("zh") { Some(Language::Chinese) }
            else if !value.is_empty() { Some(Language::English) }
            else { None }
        })
        .unwrap_or(Language::English)
}

pub fn text<'a>(language: Language, chinese: &'a str, english: &'a str) -> &'a str {
    if language.is_chinese() { chinese } else { english }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_text() {
        assert_eq!(text(Language::Chinese, "中", "En"), "中");
        assert_eq!(text(Language::English, "中", "En"), "En");
    }
}
