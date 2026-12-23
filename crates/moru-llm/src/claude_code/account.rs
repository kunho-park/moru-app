//! Who is signed in to Claude Code, and who pays: only what the program itself
//! says. moru never opens the files it keeps its sign-in in.

use std::fmt;

use serde_json::Value;

use super::program::{MINIMUM, Version};

/// Where Anthropic describes how to install Claude Code.
pub const INSTALL_PAGE: &str = "https://code.claude.com/docs/en/setup";

/// Who pays for what is asked through a sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pays {
    /// The plan, up to its limits.
    Plan,
    /// Somebody, for every answer, at Anthropic's API prices.
    Usage,
}

/// A signed-in Claude Code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub email: Option<String>,
    /// Whose bill it is, when somebody pays for every answer.
    pub organization: Option<String>,
    /// `pro`, `max`, `team`, …, as Claude Code names it.
    pub plan: Option<String>,
    pub pays: Pays,
    /// How it signed in, in Claude Code's own word: `claude.ai`, `api_key`, …
    method: String,
}

/// Claude Code on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// Where the program is; none when it was not found.
    pub program: Option<String>,
    pub version: Option<Version>,
    /// Variables that are set but do not count here, since they would have
    /// changed the account or who pays.
    pub ignored: Vec<String>,
    pub account: Result<Account, Trouble>,
}

impl Status {
    pub(super) fn failed(reason: String) -> Status {
        Status {
            program: None,
            version: None,
            ignored: Vec::new(),
            account: Err(Trouble::Failed(reason)),
        }
    }
}

/// Why Claude Code cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    NotInstalled,
    TooOld(Option<Version>),
    SignedOut,
    /// Another account, or another payer, than the one work began with.
    Switched,
    Failed(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::NotInstalled => write!(f, "Claude Code is not installed: {INSTALL_PAGE}"),
            Trouble::TooOld(Some(version)) => write!(
                f,
                "Claude Code {version} is too old, moru needs {MINIMUM} or later: run `claude update`"
            ),
            Trouble::TooOld(None) => {
                f.write_str("this Claude Code is too old: run `claude update`")
            }
            Trouble::SignedOut => {
                f.write_str("Claude Code is not signed in: run `claude auth login`")
            }
            Trouble::Switched => f.write_str(
                "Claude Code is signed in to another account now: start again to go on with that one",
            ),
            Trouble::Failed(reason) => write!(f, "Claude Code failed: {reason}"),
        }
    }
}

impl std::error::Error for Trouble {}

impl Account {
    /// What `claude auth status` printed; `None` when nobody is signed in.
    pub(super) fn read(printed: &str) -> Result<Option<Account>, Trouble> {
        // A notice may come before the answer.
        let body = printed.find('{').map_or("", |start| &printed[start..]);
        let status: Value = serde_json::from_str(body).map_err(|_| {
            Trouble::Failed("`claude auth status` printed something unexpected".into())
        })?;
        if status["loggedIn"] != true {
            return Ok(None);
        }
        let text = |key: &str| {
            status[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let method = text("authMethod").unwrap_or_default();
        let plan = text("subscriptionType");
        // An enterprise's seats may be billed by use, and Claude Code does
        // not say whether this one is.
        let pays = if method == "claude.ai" && plan.as_deref() != Some("enterprise") {
            Pays::Plan
        } else {
            Pays::Usage
        };
        Ok(Some(Account {
            email: text("email"),
            organization: text("orgName"),
            plan,
            pays,
            method,
        }))
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    /// Whether both are the same person's, with the same one paying. The plan
    /// may have changed.
    pub(super) fn is(&self, other: &Account) -> bool {
        (&self.method, &self.email, &self.organization, self.pays)
            == (&other.method, &other.email, &other.organization, other.pays)
    }

    /// Adds what only the readable form of the status names.
    pub(super) fn read_names(&mut self, printed: &str) {
        for line in printed.lines() {
            let Some((label, value)) = line.split_once(':') else {
                continue;
            };
            // `Example House · 0f0e…`: the id says nothing to a person.
            let value = value.split(" · ").next().unwrap_or(value).trim();
            let slot = match label.trim() {
                "Organization" => &mut self.organization,
                "Email" => &mut self.email,
                _ => continue,
            };
            if slot.is_none() && !value.is_empty() {
                *slot = Some(value.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_pays_for_itself_and_everything_else_costs_money() {
        let read = |method: &str, plan: &str| {
            Account::read(&format!(
                r#"{{"loggedIn": true, "authMethod": "{method}", "email": "person@example.com",
                    "orgName": "Example House", "subscriptionType": {plan}}}"#
            ))
            .unwrap()
            .unwrap()
        };
        for plan in [r#""pro""#, r#""max""#, r#""team""#, "null"] {
            assert_eq!(read("claude.ai", plan).pays, Pays::Plan, "{plan}");
        }
        for (method, plan) in [
            ("claude.ai", r#""enterprise""#),
            ("oauth_token", "null"),
            ("api_key", "null"),
            ("api_key_helper", "null"),
            ("third_party", "null"),
            ("something_new", r#""pro""#),
        ] {
            assert_eq!(read(method, plan).pays, Pays::Usage, "{method}");
        }
        let account = read("claude.ai", r#""max""#);
        assert_eq!(account.email.as_deref(), Some("person@example.com"));
        assert_eq!(account.organization.as_deref(), Some("Example House"));
        assert_eq!(account.plan.as_deref(), Some("max"));
    }

    #[test]
    fn signed_out_and_unreadable_are_told_apart() {
        let out = r#"{"loggedIn": false, "authMethod": "none"}"#;
        assert_eq!(Account::read(out), Ok(None));
        let noticed = format!("A new version is ready.\n{out}\n");
        assert_eq!(Account::read(&noticed), Ok(None));
        for printed in ["", "Usage: claude [options]", "{"] {
            assert!(matches!(Account::read(printed), Err(Trouble::Failed(_))));
        }
    }

    #[test]
    fn a_console_sign_in_names_who_is_billed() {
        let mut account =
            Account::read(r#"{"loggedIn": true, "authMethod": "oauth_token", "email": null}"#)
                .unwrap()
                .unwrap();
        assert_eq!(account.organization, None);
        account.read_names(
            "Profile: credentials-file · user_oauth · profile default\n\
             Organization: Example House · 0f0e0d0c-0000-4000-8000-000000000001\n\
             Email: person@example.com\n",
        );
        assert_eq!(account.organization.as_deref(), Some("Example House"));
        assert_eq!(account.email.as_deref(), Some("person@example.com"));
    }
}
