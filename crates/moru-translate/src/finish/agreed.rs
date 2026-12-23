//! What every line of a job is held to: the glossary it saved, what its
//! ledger decided since, its label rules, and what its own rows call the
//! things they name.

use std::collections::HashSet;

use moru_core::glossary::{TermOrigin, TermRule, vanilla};

use crate::rules::LabelRules;
use crate::sources::{StaticTerms, covering_rule};
use crate::terms::ledger::LedgerView;
use crate::terms::{Ledger, LedgerEntry, LedgerOrigin};

pub(super) struct Agreed<'a> {
    source_locale: &'a str,
    glossary: Option<&'a StaticTerms>,
    ledger: Ledger,
    decided: LedgerView,
    labels: LabelRules,
    names: StaticTerms,
}

impl<'a> Agreed<'a> {
    pub fn new(
        source_locale: &'a str,
        glossary: Option<&'a StaticTerms>,
        ledger: Ledger,
        labels: LabelRules,
    ) -> Self {
        Agreed {
            source_locale,
            glossary,
            decided: LedgerView::of(&ledger),
            ledger,
            labels: labels.with_glossary(glossary),
            names: StaticTerms::default(),
        }
    }

    /// The rules a row's source text mentions.
    pub fn rules(&self, key: &str, source: &str) -> Vec<TermRule> {
        let row = || std::iter::once((key, source));
        let mut rules = match self.glossary {
            Some(glossary) => glossary.select(row()),
            None => Vec::new(),
        };
        rules.retain(|rule| !self.decided.supersedes(rule));
        rules.extend(self.names.select(row()));
        rules.extend(self.labels.terms(row()));
        rules.extend(
            self.decided
                .select(row(), || false)
                .unwrap_or_default()
                .into_iter()
                .filter(|rule| self.decided.prompts(rule)),
        );
        rules
    }

    pub fn labels(&self) -> &LabelRules {
        &self.labels
    }

    /// Whether what `name` is called at `key` is settled by someone else: the
    /// person, everybody who shares a glossary, the game for its own things,
    /// or a mod that came translated.
    pub fn is_fixed(&self, key: &str, name: &str) -> bool {
        self.glossary
            .and_then(|glossary| covering_rule(glossary, key, name))
            .is_some_and(|rule| match rule.origin {
                TermOrigin::Extracted => rule.from_mod,
                TermOrigin::Vanilla => {
                    vanilla::game(self.source_locale).is_some_and(|game| game.defines(key))
                }
                _ => true,
            })
    }

    /// What this job itself calls `name` so far, if it settled that before.
    pub fn settled(&self, key: &str, name: &str) -> Option<String> {
        if let Some(entry) = self
            .ledger
            .get(name, &[])
            .filter(|entry| entry.origin != LedgerOrigin::Rule)
        {
            return Some(entry.target().to_owned());
        }
        covering_rule(self.glossary?, key, name)
            .filter(|rule| rule.origin == TermOrigin::Extracted && !rule.from_mod)
            .map(|rule| rule.target)
    }

    /// The name a decision of the ledger gave the thing `name` is, both as
    /// they are spelled.
    pub fn decided(&self, name: &str) -> Option<(String, String)> {
        let entry = self.ledger.get(name, &[])?;
        Some((entry.source.clone(), entry.target().to_owned()))
    }

    /// What the job's saved glossary called `name` before any decision since.
    pub fn before(&self, name: &str) -> Option<String> {
        covering_rule(self.glossary?, "", name).map(|rule| rule.target)
    }

    /// Every name some rule or decision covers, in lower case.
    pub fn covered(&self) -> HashSet<String> {
        let rules = self.glossary.map_or(&[][..], StaticTerms::rules);
        let mut covered: HashSet<String> = rules
            .iter()
            .filter(|rule| rule.key_scope.is_empty())
            .flat_map(|rule| rule.surfaces().into_iter().map(str::to_lowercase))
            .collect();
        covered.extend(self.decided.surfaces().cloned());
        covered
    }

    /// Hold everything to what the job's own rows call their things.
    pub fn name(&mut self, names: Vec<TermRule>) {
        self.names = StaticTerms::new(names);
    }

    /// Decide what `name` is called from here on.
    pub fn decide(&mut self, name: &str, rendering: &str) -> LedgerEntry {
        let keeps = name.eq_ignore_ascii_case(rendering);
        self.ledger.decide(
            name,
            (!keeps).then(|| rendering.to_owned()),
            &[],
            LedgerOrigin::Answer,
        )
    }

    /// Hold everything to what was decided since.
    pub fn refresh(&mut self) {
        self.decided = LedgerView::of(&self.ledger);
    }
}
