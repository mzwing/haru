//! Embedded language packs and locale resolution for Haru.

use serde::Deserialize;

use crate::state::Mood;

/// Localized UI strings. Templates use `{placeholder}` tokens filled during rendering.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Messages {
    /// Template for the tip line shown on summon.
    pub tip_line: String,
    /// Singular count unit (used when count is 1).
    pub unit_one: String,
    /// Plural or default count unit.
    pub unit_other: String,
    /// Template for the daily pat count line.
    pub patted: String,
    /// Template for the daily feed count line.
    pub fed: String,
    /// Template for the status dashboard.
    pub status: String,
    /// Placeholder text shown when `last_seen` is empty.
    pub never: String,
    /// Mood label for [`Mood::Waiting`].
    pub mood_waiting: String,
    /// Mood label for [`Mood::Happy`].
    pub mood_happy: String,
    /// Mood label for [`Mood::Purring`].
    pub mood_purring: String,
    /// Mood label for [`Mood::Spoiled`].
    pub mood_spoiled: String,
}

impl Messages {
    /// Returns the localized label for `mood`.
    #[must_use]
    pub const fn mood_label(&self, mood: Mood) -> &str {
        match mood {
            Mood::Waiting => self.mood_waiting.as_str(),
            Mood::Happy => self.mood_happy.as_str(),
            Mood::Purring => self.mood_purring.as_str(),
            Mood::Spoiled => self.mood_spoiled.as_str(),
        }
    }

    /// Returns the localized singular or plural unit label for `count`.
    #[must_use]
    pub const fn count_unit(&self, count: u64) -> &str {
        if count == 1 {
            self.unit_one.as_str()
        } else {
            self.unit_other.as_str()
        }
    }
}

struct Pack {
    code: &'static str,
    tips: &'static str,
    pat: &'static str,
    feed: &'static str,
    messages: &'static str,
}

const DEFAULT_PACK: Pack = Pack {
    code: "en",
    tips: include_str!("../assets/lang/en/tips.txt"),
    pat: include_str!("../assets/lang/en/pat.txt"),
    feed: include_str!("../assets/lang/en/feed.txt"),
    messages: include_str!("../assets/lang/en/messages.json"),
};

const PACKS: &[Pack] = &[
    DEFAULT_PACK,
    Pack {
        code: "zh",
        tips: include_str!("../assets/lang/zh/tips.txt"),
        pat: include_str!("../assets/lang/zh/pat.txt"),
        feed: include_str!("../assets/lang/zh/feed.txt"),
        messages: include_str!("../assets/lang/zh/messages.json"),
    },
    Pack {
        code: "ja",
        tips: include_str!("../assets/lang/ja/tips.txt"),
        pat: include_str!("../assets/lang/ja/pat.txt"),
        feed: include_str!("../assets/lang/ja/feed.txt"),
        messages: include_str!("../assets/lang/ja/messages.json"),
    },
];

/// Active localized message catalog and text pools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    /// Tip lines shown when summoning Haru.
    pub tips: Vec<&'static str>,
    /// Flavor lines shown when petting Haru.
    pub pat_flavors: Vec<&'static str>,
    /// Flavor lines shown when feeding Haru.
    pub feed_flavors: Vec<&'static str>,
    /// Localized templates and labels.
    pub messages: Messages,
}

impl Catalog {
    /// Resolves the first non-empty locale candidate to a language catalog.
    ///
    /// Reduces the selected tag to its ASCII case-insensitive primary subtag (for example,
    /// `zh-CN` and `zh_CN.UTF-8` select `zh`). Unrecognized or missing candidates fall back to
    /// English.
    ///
    /// # Panics
    ///
    /// Panics if the embedded `messages.json` for the selected pack is invalid JSON.
    #[must_use]
    pub fn resolve<'a>(candidates: impl IntoIterator<Item = &'a str>) -> Self {
        let pack = candidates
            .into_iter()
            .map(str::trim)
            .find(|candidate| !candidate.is_empty())
            .map_or(&DEFAULT_PACK, pack_for);
        let messages =
            serde_json::from_str(pack.messages).expect("embedded messages.json must be valid");

        Self {
            tips: parse_lines(pack.tips),
            pat_flavors: parse_lines(pack.pat),
            feed_flavors: parse_lines(pack.feed),
            messages,
        }
    }

    /// Returns a random tip line, falling back to `"meow."` if `tips` is empty.
    #[must_use]
    pub fn random_tip(&self) -> &'static str {
        pick(&self.tips)
    }

    /// Returns a random pat flavor line, falling back to `"meow."` if `pat_flavors` is empty.
    #[must_use]
    pub fn random_pat_flavor(&self) -> &'static str {
        pick(&self.pat_flavors)
    }

    /// Returns a random feed flavor line, falling back to `"meow."` if `feed_flavors` is empty.
    #[must_use]
    pub fn random_feed_flavor(&self) -> &'static str {
        pick(&self.feed_flavors)
    }
}

fn pick(items: &[&'static str]) -> &'static str {
    fastrand::choice(items).copied().unwrap_or("meow.")
}

fn parse_lines(raw: &'static str) -> Vec<&'static str> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

fn pack_for(locale: &str) -> &'static Pack {
    let tag = locale.split(['-', '_', '.']).next().unwrap_or_default();

    PACKS
        .iter()
        .find(|pack| pack.code.eq_ignore_ascii_case(tag))
        .unwrap_or(&DEFAULT_PACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_packs_parse_with_content_and_placeholders() {
        for pack in PACKS {
            let messages: Messages = serde_json::from_str(pack.messages)
                .unwrap_or_else(|err| panic!("{} messages.json invalid: {err}", pack.code));
            assert!(
                !parse_lines(pack.tips).is_empty(),
                "{} has no tips",
                pack.code
            );
            assert!(
                !parse_lines(pack.pat).is_empty(),
                "{} has no pat flavors",
                pack.code
            );
            assert!(
                !parse_lines(pack.feed).is_empty(),
                "{} has no feed flavors",
                pack.code
            );
            assert!(
                messages.tip_line.contains("{tip}"),
                "{}: tip_line",
                pack.code
            );
            assert!(
                messages.patted.contains("{n}") && messages.patted.contains("{unit}"),
                "{}: patted",
                pack.code
            );
            assert!(
                messages.fed.contains("{n}") && messages.fed.contains("{unit}"),
                "{}: fed",
                pack.code
            );
            for token in [
                "{mood}",
                "{pats}",
                "{feeds}",
                "{total_pats}",
                "{total_feeds}",
                "{last_seen}",
            ] {
                assert!(
                    messages.status.contains(token),
                    "{}: status missing {token}",
                    pack.code
                );
            }
        }
    }

    #[test]
    fn resolve_normalizes_subtags_and_respects_precedence() {
        assert_eq!(
            Catalog::resolve(["", "   ", "zh-CN", "ja"])
                .messages
                .mood_happy,
            "开心"
        );
        assert_eq!(
            Catalog::resolve(["zh_CN.UTF-8"]).messages.mood_happy,
            "开心"
        );
        assert_eq!(Catalog::resolve(["EN"]).messages.mood_happy, "happy");
        assert_eq!(
            Catalog::resolve([" ja-JP "]).messages.mood_happy,
            "ごきげん"
        );
        assert_eq!(Catalog::resolve(["xx", "zh"]).messages.mood_happy, "happy");
        assert_eq!(Catalog::resolve([]).messages.mood_happy, "happy");
        assert_eq!(Catalog::resolve(["   "]).messages.mood_happy, "happy");
    }
}
