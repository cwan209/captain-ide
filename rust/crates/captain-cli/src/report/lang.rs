//! The language of the text around the report's figures.

/// `--lang`; Chinese when it isn't given, like the hints the daemon writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

impl Lang {
    #[must_use]
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("en") => Self::En,
            _ => Self::Zh,
        }
    }

    pub(super) fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    /// `3 次运行`, `3 runs`; `en` is the singular.
    pub(super) fn count(self, n: impl TryInto<u64>, zh: &str, en: &str) -> String {
        let n = n.try_into().unwrap_or(u64::MAX);
        match self {
            Self::Zh => format!("{n} {zh}"),
            Self::En if n == 1 => format!("{n} {en}"),
            Self::En => format!("{n} {en}s"),
        }
    }
}
