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

    /// The rules the rows `texts` (`key, source`) mention.
    pub fn rules(&self, texts: &[(&str, &str)]) -> Vec<TermRule> {
        let rows = || texts.iter().copied();
        let mut rules = match self.glossary {
            Some(glossary) => glossary.select(rows()),
            None => Vec::new(),
        };
        rules.retain(|rule| !self.decided.supersedes(rule));
        rules.extend(self.names.select(rows()));
        rules.extend(self.labels.terms(rows()));
        rules.extend(
            self.decided
                .select(rows(), || false)
                .unwrap_or_default()
                .into_iter()
                .filter(|rule| self.decided.prompts(rule)),
        );
        rules
    }

    /// What the pack's own things are called, as far as a name was settled.
    pub fn own_names(&self) -> Vec<TermRule> {
        let saved = self.glossary.map_or(&[][..], StaticTerms::rules);
        let saved = saved
            .iter()
            .filter(|rule| rule.origin == TermOrigin::Extracted && !self.decided.supersedes(rule));
        let own = saved.chain(self.names.rules()).cloned();
        own.chain(self.ledger.rules()).collect()
    }

    pub fn labels(&self) -> &LabelRules {
        &self.labels
    }

    /// What `name` is called at `key` when someone else settles that: the
    /// person, everybody who shares a glossary, the game for its own things,
    /// or a mod that came translated.
    pub fn fixed(&self, key: &str, name: &str) -> Option<String> {
        let rule = covering_rule(self.glossary?, key, name)?;
        let theirs = match rule.origin {
            TermOrigin::Extracted => rule.from_mod,
            TermOrigin::Vanilla => {
                vanilla::game(self.source_locale).is_some_and(|game| game.defines(key))
            }
            _ => true,
        };
        theirs.then_some(rule.target)
    }

    /// What this job itself settled that `name` is called at `key`: nothing,
    /// one name, or one for each meaning it has.
    pub fn settled(&self, key: &str, name: &str) -> Vec<String> {
        let wanted = name.to_lowercase();
        let mut settled: Vec<String> = Vec::new();
        let decided = self.decided.select([(key, name)], || false);
        for rule in decided.unwrap_or_default() {
            if rule.source.to_lowercase() == wanted && !settled.contains(&rule.target) {
                settled.push(rule.target);
            }
        }
        if settled.is_empty() {
            let covering = self
                .glossary
                .and_then(|glossary| covering_rule(glossary, key, name));
            let own = covering
                .filter(|rule| rule.origin == TermOrigin::Extracted && !rule.from_mod)
                .map(|rule| rule.target);
            settled.extend(own);
        }
        settled
    }

    /// The name a decision of the ledger gave the thing `name` is in `scope`.
    pub fn decided(&self, name: &str, scope: &[String]) -> Option<&LedgerEntry> {
        self.ledger.get(name, scope)
    }

    /// What the job's saved glossary called `name` before any decision since.
    pub fn before(&self, name: &str) -> Option<String> {
        covering_rule(self.glossary?, "", name).map(|rule| rule.target)
    }

    /// Every name a rule or decision covers wherever it stands, in lower
    /// case.
    pub fn covered(&self) -> HashSet<String> {
        let rules = self.glossary.map_or(&[][..], StaticTerms::rules);
        let decided = self.ledger.rules();
        rules
            .iter()
            .chain(&decided)
            .filter(|rule| rule.key_scope.is_empty())
            .flat_map(|rule| rule.surfaces().into_iter().map(str::to_lowercase))
            .collect()
    }

    /// Hold everything to what the job's own rows call their things.
    pub fn name(&mut self, names: Vec<TermRule>) {
        self.names = StaticTerms::new(names);
    }

    /// Decide what `name` is called in `scope` from here on.
    pub fn decide(&mut self, name: &str, scope: &[String], rendering: &str) -> LedgerEntry {
        let keeps = name.eq_ignore_ascii_case(rendering);
        self.ledger.decide(
            name,
            (!keeps).then(|| rendering.to_owned()),
            scope,
            LedgerOrigin::Answer,
        )
    }

    /// Hold everything to what was decided since.
    pub fn refresh(&mut self) {
        self.decided = LedgerView::of(&self.ledger);
    }
}
