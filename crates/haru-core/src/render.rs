//! Terminal output rendering for Haru.

use crate::art;
use crate::lang::Catalog;
use crate::state::{State, VisitKind};

/// Renders the summon view with a sound, neutral cat pose, and localized tip.
#[must_use]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "templates use {placeholder} tokens from messages.json"
)]
pub fn summon(catalog: &Catalog) -> String {
    let tip = catalog
        .messages
        .tip_line
        .replace("{tip}", catalog.random_tip());

    format!(
        "{}\n\n{}\n\n{tip}",
        art::random_sound(VisitKind::Summon),
        art::random_cat(VisitKind::Summon)
    )
}

/// Renders the response for petting Haru using the state after the pat is recorded.
#[must_use]
pub fn pat(catalog: &Catalog, state: &State) -> String {
    render_reaction(
        VisitKind::Pat,
        catalog.random_pat_flavor(),
        &catalog.messages.patted,
        state.pats_today,
        catalog.messages.count_unit(state.pats_today),
    )
}

/// Renders the response for feeding Haru using the state after the feed is recorded.
#[must_use]
pub fn feed(catalog: &Catalog, state: &State) -> String {
    render_reaction(
        VisitKind::Feed,
        catalog.random_feed_flavor(),
        &catalog.messages.fed,
        state.feeds_today,
        catalog.messages.count_unit(state.feeds_today),
    )
}

/// Renders the status dashboard without a cat illustration.
#[must_use]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "templates use {placeholder} tokens from messages.json"
)]
pub fn status(catalog: &Catalog, state: &State) -> String {
    let messages = &catalog.messages;
    let last_seen = if state.last_seen.is_empty() {
        messages.never.as_str()
    } else {
        state.last_seen.as_str()
    };

    messages
        .status
        .replace("{mood}", messages.mood_label(state.mood()))
        .replace("{pats}", &state.pats_today.to_string())
        .replace("{feeds}", &state.feeds_today.to_string())
        .replace("{total_pats}", &state.total_pats.to_string())
        .replace("{total_feeds}", &state.total_feeds.to_string())
        .replace("{last_seen}", last_seen)
}

#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "templates use {placeholder} tokens from messages.json"
)]
fn render_reaction(
    visit: VisitKind,
    flavor: &str,
    template: &str,
    count: u64,
    unit: &str,
) -> String {
    let count_line = template
        .replace("{n}", &count.to_string())
        .replace("{unit}", unit);

    format!(
        "{}\n\n{}\n\n{flavor}\n{count_line}",
        art::random_sound(visit),
        art::random_cat(visit)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summon_fills_tip_placeholder() {
        let catalog = Catalog::resolve(["en"]);
        let out = summon(&catalog);

        assert_eq!(out.split("\n\n").count(), 3);
        assert!(out.contains("tip: "));
        assert!(!out.contains('{'), "unfilled placeholder left in: {out}");
    }

    #[test]
    fn pat_pluralizes_in_english() {
        let catalog = Catalog::resolve(["en"]);
        let one = State {
            pats_today: 1,
            ..State::default()
        };
        let two = State {
            pats_today: 2,
            ..State::default()
        };

        let one_out = pat(&catalog, &one);
        let two_out = pat(&catalog, &two);
        assert!(one_out.contains("1 time today"));
        assert!(two_out.contains("2 times today"));
        assert!(!one_out.contains('{') && !two_out.contains('{'));
    }

    #[test]
    fn feed_fills_count_line() {
        let catalog = Catalog::resolve(["en"]);
        let state = State {
            feeds_today: 3,
            ..State::default()
        };
        let out = feed(&catalog, &state);

        assert!(out.contains("3 times today"));
        assert!(!out.contains('{'), "unfilled placeholder left in: {out}");
    }

    #[test]
    fn status_fills_english_and_chinese_templates() {
        let state = State {
            last_seen: "2026-07-06".to_owned(),
            pats_today: 5,
            feeds_today: 1,
            total_pats: 42,
            total_feeds: 9,
        };

        let en_out = status(&Catalog::resolve(["en"]), &state);
        assert!(en_out.contains("mood: purring"));
        assert!(en_out.contains("pats today: 5"));
        assert!(en_out.contains("last seen: 2026-07-06"));
        assert!(
            !en_out.contains('{'),
            "unfilled placeholder left in: {en_out}"
        );

        let zh_out = status(&Catalog::resolve(["zh"]), &state);
        assert!(zh_out.contains("Haru 状态"));
        assert!(zh_out.contains("心情：呼噜噜"));
        assert!(zh_out.contains("上次见面：2026-07-06"));
        assert!(
            !zh_out.contains('{'),
            "unfilled placeholder left in: {zh_out}"
        );
    }

    #[test]
    fn status_shows_never_when_last_seen_is_empty() {
        let state = State::default();

        let en_out = status(&Catalog::resolve(["en"]), &state);
        assert!(en_out.contains("last seen: never"));
        assert!(!en_out.contains('{'));

        let zh_out = status(&Catalog::resolve(["zh"]), &state);
        assert!(zh_out.contains("上次见面：还没见过"));
        assert!(!zh_out.contains('{'));
    }
}
