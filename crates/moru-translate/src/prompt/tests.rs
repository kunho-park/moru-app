use indexmap::IndexMap;

use super::*;

#[test]
fn reads_json_mode_answers() {
    let answer = r#"{"translations": {"a": "가", "b": "나"}}"#;
    let parsed = parse_translations(answer).unwrap();
    assert_eq!(parsed["a"], "가");
    assert_eq!(parsed.len(), 2);
}

#[test]
fn reads_chat_adapter_markers() {
    let answer = "[[ ## translations ## ]]\n{\"a\": \"가\"}\n\n[[ ## completed ## ]]\n";
    assert_eq!(parse_translations(answer).unwrap()["a"], "가");
    let fixed = "[[ ## fixed_translation ## ]]\n고친 문장\n\n[[ ## completed ## ]]";
    assert_eq!(parse_fixed_translation(fixed).unwrap(), "고친 문장");
}

#[test]
fn a_translations_field_given_as_a_string_is_read_too() {
    let answer = r#"{"translations": "{\"a\": \"가\"}"}"#;
    assert_eq!(parse_translations(answer).unwrap()["a"], "가");
}

#[test]
fn refuses_answers_without_the_field() {
    assert!(parse_translations("I cannot comply.").is_err());
    assert!(parse_translations(r#"{"other": {}}"#).is_err());
    assert!(parse_translations(r#"{"translations": {"a": 1}}"#).is_err());
    assert!(parse_fixed_translation(r#"{"translations": {}}"#).is_err());
}

#[test]
fn entries_use_python_separators() {
    let entries: IndexMap<String, String> = [
        ("a".to_owned(), "x \"q\"\n".to_owned()),
        ("b".to_owned(), "한".to_owned()),
    ]
    .into();
    assert_eq!(
        python_json_object(&entries),
        r#"{"a": "x \"q\"\n", "b": "한"}"#
    );
}

#[test]
fn dedent_and_splitlines_follow_python() {
    assert_eq!(dedent("  a\n    b\n  \n  c"), "a\n  b\n\nc");
    assert_eq!(python_splitlines("a\r\nb\n\nc\n"), vec!["a", "b", "", "c"]);
}

#[test]
fn speech_level_only_applies_to_korean() {
    let ko = style_directives("ko_kr", SpeechLevel::Hage, TermStyle::Auto);
    assert!(ko.contains("하게체"));
    let ja = style_directives("ja_jp", SpeechLevel::Hage, TermStyle::Translate);
    assert!(!ja.contains("하게체"));
    assert!(ja.contains("prefer translating"));
}

#[test]
fn tiers_and_artifacts() {
    assert_eq!(Tier::of_model("ollama/qwen3:8b"), Tier::Local);
    assert_eq!(Tier::of_model("anthropic/claude-sonnet-4-5"), Tier::Default);
    assert!(
        Prompts::new(Tier::Default, "en_us", "ko_kr")
            .artifact()
            .is_some()
    );
    assert!(
        Prompts::new(Tier::Local, "en_us", "ko_kr")
            .artifact()
            .is_none()
    );
    assert!(
        Prompts::new(Tier::Default, "en_us", "de_de")
            .artifact()
            .is_none()
    );
}
