//! ASCII cat poses and action sounds for Haru.

use crate::state::VisitKind;

const NEUTRAL_CATS: [&str; 7] = [
    " /\\_/\\\n( o.o )\n > ^ <",
    " /\\_/\\\n( -.- )\n > ^ <",
    " /\\_/\\\n( o.o )\n z z z",
    " /\\_/\\\n( ^.^ )\n > ^ <",
    " /\\_/\\\n( o_o )\n > . <",
    " /\\_/\\\n( u.u )\n > ^ <",
    " /\\_/\\\n( o.- )\n > ^ <",
];

const PAT_CATS: [&str; 5] = [
    " /\\_/\\\n( =^.^= )\n /  > <3",
    " /\\_/\\\n( ^w^ )\n /  >  ",
    " /\\_/\\\n( >w< )\n /  > <3",
    " /\\_/\\\n( ^-^ )\n (  > <3",
    " /\\_/\\\n( =^w^= )\n /  >  ",
];

const FEED_CATS: [&str; 5] = [
    " /\\_/\\\n( o.o )\n /  > *",
    " /\\_/\\\n( =w= )\n /  > ~",
    " /\\_/\\\n( ^.^ )\n /  > @",
    " /\\_/\\\n( -.- )\n /  > =",
    " /\\_/\\\n( o.o )\n (  > o",
];

const SUMMON_SOUNDS: [&str; 10] = [
    "meow.", "mrrp.", "mew.", "meow?", "mrow.", "nya.", "prrp?", "meow!", "mrrl...", "mew mew.",
];

const PAT_SOUNDS: [&str; 10] = [
    "purr...",
    "prrr.",
    "*purr*",
    "purrrr.",
    "chirp.",
    "mrrp!",
    "*happy purr*",
    "brrrp.",
    "*leans in*",
    "trrrl.",
];

const FEED_SOUNDS: [&str; 10] = [
    "munch munch.",
    "nom nom.",
    "crunch crunch.",
    "om nom.",
    "*chomp*",
    "munch.",
    "nom.",
    "*happy chewing*",
    "gnaw gnaw.",
    "mlem.",
];

/// Returns a random ASCII cat pose for `visit`.
#[must_use]
pub fn random_cat(visit: VisitKind) -> &'static str {
    match visit {
        VisitKind::Summon => pick(&NEUTRAL_CATS),
        VisitKind::Pat => pick(&PAT_CATS),
        VisitKind::Feed => pick(&FEED_CATS),
    }
}

/// Returns a random sound line for `visit`.
#[must_use]
pub fn random_sound(visit: VisitKind) -> &'static str {
    match visit {
        VisitKind::Summon => pick(&SUMMON_SOUNDS),
        VisitKind::Pat => pick(&PAT_SOUNDS),
        VisitKind::Feed => pick(&FEED_SOUNDS),
    }
}

fn pick<const N: usize>(pool: &[&'static str; N]) -> &'static str {
    const { assert!(N > 0, "pool must not be empty") };

    pool[fastrand::usize(..N)]
}
