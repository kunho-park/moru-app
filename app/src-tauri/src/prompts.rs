//! Words for the native spending prompts, in the app's language: a short
//! question and the numbers behind it.

use moru_llm::Model;

use crate::models::{is_chatgpt, is_local_provider, rated};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    Ko,
    En,
    Ja,
    Zh,
}

impl Lang {
    pub(crate) fn of(locale: &str) -> Self {
        match locale {
            "en" => Self::En,
            "ja" => Self::Ja,
            "zh-CN" => Self::Zh,
            _ => Self::Ko,
        }
    }

    pub(crate) fn pick(self, [ko, en, ja, zh]: [&str; 4]) -> &str {
        match self {
            Self::Ko => ko,
            Self::En => en,
            Self::Ja => ja,
            Self::Zh => zh,
        }
    }
}

/// The prompt before a paid retranslation of `rows` selected lines.
pub(crate) fn retranslate(lang: Lang, model: &Model, rows: usize) -> (&'static str, String) {
    let title = lang.pick([
        "고른 줄 다시 번역",
        "Retranslate lines",
        "選んだ行を再翻訳",
        "重新翻译所选行",
    ]);
    let (name, rows) = (&model.name, count(rows));
    let question = match lang {
        Lang::Ko => format!("{name} 모델로 {rows}줄을 다시 번역할까요?"),
        Lang::En => format!("Retranslate {rows} lines with {name}?"),
        Lang::Ja => format!("{name} で {rows} 行を再翻訳しますか？"),
        Lang::Zh => format!("使用 {name} 重新翻译 {rows} 行吗？"),
    };
    let price = price(lang, model);
    (
        title,
        format!("{question}\n{}/{} · {price}", model.provider, model.id),
    )
}

/// What a call to `model` costs: nothing on the person's own machine, the
/// ChatGPT plan, list prices per million tokens, or unknown.
pub(crate) fn price(lang: Lang, model: &Model) -> String {
    if is_local_provider(&model.provider) {
        return lang
            .pick(["로컬 · $0", "Local · $0", "ローカル · $0", "本地 · $0"])
            .into();
    }
    if is_chatgpt(model) {
        return lang
            .pick([
                "ChatGPT 요금제",
                "ChatGPT plan",
                "ChatGPT プラン",
                "ChatGPT 套餐",
            ])
            .into();
    }
    if !rated(model) {
        return unpriced(lang).into();
    }
    let input = usd(model.cost.rates.input);
    let output = usd(model.cost.rates.output);
    match lang {
        Lang::Ko => format!("100만 토큰당 입력 {input} · 출력 {output}"),
        Lang::En => format!("{input} in · {output} out per 1M tokens"),
        Lang::Ja => format!("100万トークンあたり 入力 {input} · 出力 {output}"),
        Lang::Zh => format!("每百万词元 输入 {input} · 输出 {output}"),
    }
}

/// No list price to show.
pub(crate) fn unpriced(lang: Lang) -> &'static str {
    lang.pick(["단가 정보 없음", "Price unknown", "単価不明", "单价未知"])
}

/// Dollars with at most four decimals: $3, $0.15, $0.0125.
pub(crate) fn usd(value: f64) -> String {
    let text = format!("{value:.4}");
    format!("${}", text.trim_end_matches('0').trim_end_matches('.'))
}

/// A count with thousands separators, as every app language writes it: 12,034.
pub(crate) fn count(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use moru_llm::Protocol;

    use super::*;

    #[test]
    fn prices_and_counts_read_as_short_numbers() {
        assert_eq!(usd(3.0), "$3");
        assert_eq!(usd(0.15), "$0.15");
        assert_eq!(usd(0.012_54), "$0.0125");
        assert_eq!(usd(0.0), "$0");
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(12_034), "12,034");
        assert_eq!(count(1_234_567), "1,234,567");
        let mut model = Model::unlisted("anthropic", "fixture", Protocol::AnthropicMessages, "");
        assert_eq!(price(Lang::En, &model), "Price unknown");
        model.cost.rates.input = 3.0;
        model.cost.rates.output = 15.0;
        assert_eq!(price(Lang::Ko, &model), "100만 토큰당 입력 $3 · 출력 $15");
        assert_eq!(
            price(Lang::of("en"), &model),
            "$3 in · $15 out per 1M tokens"
        );
        assert_eq!(Lang::of("fr"), Lang::Ko);
    }
}
