//! Ports of `tests/test_translator_module.py` (`check_protected`,
//! `strip_invented_formatting`) plus validator cases the pipeline tests
//! rely on.

use super::*;

fn map(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[test]
fn check_protected_counts_tokens() {
    assert!(check_protected("x {{PH1}}", Some("y {{PH1}}")).is_empty());
    assert!(!check_protected("x {{PH1}}", Some("y")).is_empty());
    assert!(!check_protected("x", Some("y {{PH1}}")).is_empty());
    assert!(!check_protected("x", None).is_empty());
    assert!(!check_protected("x", Some("  ")).is_empty());
}

#[test]
fn strip_invented_formatting_repairs_only_formatting() {
    assert_eq!(
        strip_invented_formatting("{{COLOR1}}Enchanted", "{{COLOR1}}마법 부여됨{{RESET2}}"),
        "{{COLOR1}}마법 부여됨"
    );
    assert_eq!(
        strip_invented_formatting("{{COLOR1}}x", "{{COLOR1}}가{{COLOR1}}나"),
        "{{COLOR1}}가나"
    );
    let out = strip_invented_formatting("plain", "값 {{ARG9}}");
    assert!(out.contains("{{ARG9}}"));
    assert!(!check_protected("plain", Some(&out)).is_empty());
    assert_eq!(
        strip_invented_formatting("{{ARG}} x", "{{ARG}} 가"),
        "{{ARG}} 가"
    );
}

#[test]
fn reordered_numbered_arguments_only_warn() {
    let result = Validator::default().validate(
        &map(&[("k", "Added %1$s to %2$s")]),
        &map(&[("k", "%2$s에 %1$s을(를) 더했습니다")]),
    );
    assert!(result.is_valid);
    assert_eq!(result.issues[0].issue_type, IssueType::PlaceholderOrder);
}

#[test]
fn colour_and_length_checks() {
    let result = Validator::default().validate(
        &map(&[("a", "§aGreen text"), ("b", "Short"), ("c", "Same text")]),
        &map(&[
            ("a", "초록 글자"),
            ("b", "아주아주아주아주아주아주아주아주 긴 번역"),
            ("c", "Same text"),
        ]),
    );
    let kinds: Vec<_> = result
        .issues
        .iter()
        .map(|i| (i.key.as_str(), i.issue_type))
        .collect();
    assert_eq!(
        kinds,
        [
            ("a", IssueType::PlaceholderCount),
            ("a", IssueType::ColorCode),
            ("b", IssueType::LengthRatio),
            ("c", IssueType::Untranslated),
        ]
    );
}

#[test]
fn glossary_aliases_respect_ascii_word_boundaries() {
    let glossary = Glossary {
        term_rules: vec![TermRule {
            term_ko: "네더".to_owned(),
            aliases: vec!["Nether".to_owned()],
        }],
        proper_noun_rules: Vec::new(),
    };
    let validator = Validator::new(Some(glossary));
    let result = validator.validate(
        &map(&[("a", "Enter the Nether"), ("b", "Netherite Ingot")]),
        &map(&[("a", "지옥으로"), ("b", "네더라이트 주괴")]),
    );
    assert_eq!(result.issues.len(), 1);
    assert_eq!(result.issues[0].issue_type, IssueType::GlossaryTermMismatch);
}
