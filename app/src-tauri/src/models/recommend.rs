//! Which of a provider's models moru suggests for what. The rule names model
//! families, so a version released later takes over by itself.

use serde::Serialize;

use super::plan;
use crate::claude_code;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Use {
    TranslateModel,
    LeadModel,
    /// A chat that grows long.
    LongChat,
    ReviewModel,
}

/// The models `<prefix><version><suffix>`.
struct Family {
    prefix: &'static str,
    suffix: &'static str,
    uses: &'static [Use],
}

const CHATGPT: &[Family] = &[
    Family {
        prefix: "gpt-",
        suffix: "-luna",
        uses: &[Use::TranslateModel, Use::LeadModel],
    },
    Family {
        prefix: "gpt-",
        suffix: "-sol",
        uses: &[Use::LongChat],
    },
];

const ANTHROPIC: &[Family] = &[
    Family {
        prefix: "claude-haiku-",
        suffix: "",
        uses: &[Use::TranslateModel],
    },
    Family {
        prefix: "claude-sonnet-",
        suffix: "",
        uses: &[Use::ReviewModel],
    },
];

impl Family {
    /// The version in `id`: `6.1` or `5-5`. Not an alias (`-latest`), another
    /// variant (`-pro`) or a dated copy (`-20251001`).
    fn version(&self, id: &str) -> Option<Vec<u16>> {
        id.strip_prefix(self.prefix)?
            .strip_suffix(self.suffix)?
            .split(['.', '-'])
            .map(|part| (part.len() < 4).then(|| part.parse().ok())?)
            .collect()
    }
}

/// The suggested ones among a provider's models.
pub(crate) struct Recommended<'a>(Vec<(&'a str, &'static [Use])>);

/// The newest listed model of each family `provider` is known for.
pub(crate) fn among<'a>(
    provider: &str,
    ids: impl Iterator<Item = &'a str> + Clone,
) -> Recommended<'a> {
    let families = if plan::is_plan_provider(provider) {
        CHATGPT
    } else if provider == "anthropic" || provider == claude_code::PROVIDER {
        ANTHROPIC
    } else {
        &[]
    };
    Recommended(
        families
            .iter()
            .filter_map(|family| {
                let (_, id) = ids
                    .clone()
                    .filter_map(|id| Some((family.version(id)?, id)))
                    .max_by(|(a, _), (b, _)| a.cmp(b))?;
                Some((id, family.uses))
            })
            .collect(),
    )
}

impl Recommended<'_> {
    pub(crate) fn uses(&self, id: &str) -> &'static [Use] {
        self.0
            .iter()
            .find(|(known, _)| *known == id)
            .map_or(&[], |(_, uses)| uses)
    }
}

#[cfg(test)]
mod tests {
    use super::super::CHATGPT_PROVIDER;
    use super::super::plan::CODEX_PROVIDER;
    use super::Use::{LeadModel, LongChat, ReviewModel, TranslateModel};
    use super::*;

    fn picks(provider: &str, ids: &[&'static str]) -> Vec<(&'static str, &'static [Use])> {
        let recommended = among(provider, ids.iter().copied());
        ids.iter()
            .map(|id| (*id, recommended.uses(id)))
            .filter(|(_, uses)| !uses.is_empty())
            .collect()
    }

    #[test]
    fn a_plans_newest_listed_luna_translates_and_chats() {
        for provider in [CHATGPT_PROVIDER, CODEX_PROVIDER] {
            assert_eq!(
                picks(
                    provider,
                    &[
                        "gpt-6.2-sol",
                        "gpt-6.1-terra",
                        "gpt-5.6-luna",
                        "gpt-6-luna",
                        "gpt-6-luna-pro",
                        "gpt-6-luna-decisions",
                        "gpt-6.1-sol",
                    ]
                ),
                [
                    ("gpt-6.2-sol", &[LongChat][..]),
                    ("gpt-6-luna", &[TranslateModel, LeadModel][..]),
                ]
            );
            // Versions this build has never heard of, compared as numbers.
            assert_eq!(
                picks(provider, &["gpt-6.9-luna", "gpt-6.10-luna", "gpt-6-luna"]),
                [("gpt-6.10-luna", &[TranslateModel, LeadModel][..])]
            );
            // An account without a family has no stand-in made up for it.
            assert!(picks(provider, &["gpt-6.1-terra", "o9"]).is_empty());
        }
    }

    #[test]
    fn anthropics_newest_haiku_translates_and_sonnet_reviews() {
        assert_eq!(
            picks(
                "anthropic",
                &[
                    "claude-haiku-4-5",
                    "claude-haiku-4-5-20251001",
                    "claude-haiku-5-5",
                    "claude-haiku-latest",
                    "claude-opus-5-5",
                    "claude-sonnet-5",
                    "claude-sonnet-5-5",
                ]
            ),
            [
                ("claude-haiku-5-5", &[TranslateModel][..]),
                ("claude-sonnet-5-5", &[ReviewModel][..]),
            ]
        );
        assert_eq!(
            picks("anthropic", &["claude-haiku-5-5", "claude-haiku-7"]),
            [("claude-haiku-7", &[TranslateModel][..])]
        );
        assert!(picks("openrouter", &["claude-haiku-5-5", "gpt-6-luna"]).is_empty());
    }
}
