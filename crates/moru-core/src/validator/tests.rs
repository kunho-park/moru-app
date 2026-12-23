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
fn values_may_change_places_but_each_is_shown_as_often() {
    let issues = |source: &str, target: &str| {
        let result = Validator::default().validate(&map(&[("k", source)]), &map(&[("k", target)]));
        assert!(result.is_valid);
        result.issues
    };
    let reordered = "%2$s에 %1$s을(를) 더했습니다";
    assert!(issues("Added %1$s to %2$s", reordered).is_empty());
    assert!(issues("Added %s to %s", reordered).is_empty());
    let twice = issues("Added %s to %s", "%1$s에 %1$s을(를) 더했습니다");
    assert_eq!(twice[0].issue_type, IssueType::PlaceholderOrder);
}

#[test]
fn a_percent_before_a_letter_the_game_never_formats_is_prose() {
    let kinds = |source: &str, target: &str| -> Vec<IssueType> {
        Validator::default()
            .validate(&map(&[("k", source)]), &map(&[("k", target)]))
            .issues
            .into_iter()
            .map(|issue| issue.issue_type)
            .collect()
    };
    assert_eq!(
        kinds(
            "Damage grows by 0.2% per level",
            "레벨마다 피해가 0.2%p 늘어요"
        ),
        []
    );
    assert_eq!(
        kinds("A 25% chance to dodge", "Eine 25%ige Chance auszuweichen"),
        []
    );
    // Beside a value the game formats the line, and `%p` breaks it.
    assert_eq!(
        kinds("+%s percentage points", "+%s%p"),
        [IssueType::PlaceholderCount]
    );
    assert_eq!(
        kinds("+%s percent", "%s% 증가"),
        [IssueType::PlaceholderCount]
    );
    // Real specifiers still count, and `%%` stays one.
    assert_eq!(
        kinds("%s grows by 0.2 points", "0.2 늘어요"),
        [IssueType::PlaceholderCount]
    );
    assert_eq!(
        kinds("Grows by 5%", "%d 늘어요"),
        [IssueType::PlaceholderCount]
    );
    assert_eq!(kinds("Grows by 5%%", "5%%p 늘어요"), []);
}

#[test]
fn a_lost_guidebook_reset_is_counted() {
    let result = Validator::default().validate(
        &map(&[("k", "$(item)Drones/$ fly")]),
        &map(&[("k", "$(item)드론은 날아요")]),
    );
    assert_eq!(result.errors_count, 1);
    assert_eq!(
        result.issues[0].message,
        "Placeholder count mismatch for patchouli_macro: source=2, translated=1"
    );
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
            target: "네더".to_owned(),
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
