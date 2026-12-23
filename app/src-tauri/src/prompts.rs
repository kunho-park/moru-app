//! Words for the native prompts before money is spent or saved data is
//! deleted, in the app's language: a short question and the numbers behind it.

use moru_llm::Model;

use crate::claude_code;
use crate::models::{free_api, is_local_provider, plan::is_plan, rated};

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

/// The prompt before a paid retranslation of `rows` selected lines with
/// `chain`, its own model first: what `cost` says the lines may cost, then
/// each fallback with its price, as a job's start question names them.
pub(crate) fn retranslate(
    lang: Lang,
    chain: &[Model],
    rows: usize,
    cost: &str,
) -> (&'static str, String) {
    let title = lang.pick([
        "고른 줄 다시 번역",
        "Retranslate lines",
        "選んだ行を再翻訳",
        "重新翻译所选行",
    ]);
    let model = &chain[0];
    let (name, rows) = (&model.name, count(rows));
    let question = match lang {
        Lang::Ko => format!("{name} 모델로 {rows}줄을 다시 번역할까요?"),
        Lang::En => format!("Retranslate {rows} lines with {name}?"),
        Lang::Ja => format!("{name} で {rows} 行を再翻訳しますか？"),
        Lang::Zh => format!("使用 {name} 重新翻译 {rows} 行吗？"),
    };
    let mut message = format!("{question}\n{}/{} · {cost}", model.provider, model.id);
    let label = lang.pick(["대체", "Fallback", "代替", "备用"]);
    for fallback in &chain[1..] {
        message.push_str(&format!(
            "\n{label} {}/{} · {}",
            fallback.provider,
            fallback.id,
            price(lang, fallback)
        ));
    }
    (title, message)
}

/// What a job deletion asks about: the jobs by state, how many of them are
/// on the site, and their size on disk when it was quick to count.
pub(crate) struct JobsToDelete<'a> {
    pub(crate) paused: usize,
    pub(crate) completed: usize,
    pub(crate) cancelled: usize,
    pub(crate) published: usize,
    pub(crate) site: Option<&'a str>,
    pub(crate) bytes: Option<u64>,
    pub(crate) confirmed_batches: usize,
    pub(crate) unverified_batches: usize,
    pub(crate) pending_submissions: usize,
}

/// The one prompt before jobs are deleted.
pub(crate) fn delete_jobs(lang: Lang, jobs: &JobsToDelete<'_>) -> (&'static str, String) {
    let title = lang.pick(["작업 삭제", "Delete jobs", "作業を削除", "删除任务"]);
    let total = jobs.paused + jobs.completed + jobs.cancelled;
    let n = count(total);
    let mut lines = vec![match lang {
        Lang::Ko => format!("작업 {n}개를 지울까요?"),
        Lang::En if total == 1 => "Delete 1 job?".to_owned(),
        Lang::En => format!("Delete {n} jobs?"),
        Lang::Ja => format!("作業 {n} 件を削除しますか？"),
        Lang::Zh => format!("删除 {n} 个任务吗？"),
    }];
    let states: Vec<String> = [
        (jobs.paused, ["일시정지", "paused", "一時停止", "已暂停"]),
        (jobs.completed, ["완료", "completed", "完了", "已完成"]),
        (jobs.cancelled, ["중지", "cancelled", "中止", "已取消"]),
    ]
    .into_iter()
    .filter(|(jobs, _)| *jobs > 0)
    .map(|(jobs, words)| {
        let (n, word) = (count(jobs), lang.pick(words));
        match lang {
            Lang::En => format!("{n} {word}"),
            _ => format!("{word} {n}"),
        }
    })
    .collect();
    lines.push(states.join(" · "));
    if jobs.confirmed_batches > 0 {
        let n = count(jobs.confirmed_batches);
        lines.push(match lang {
            Lang::Ko => format!("제출된 배치 {n}개 취소"),
            Lang::En if jobs.confirmed_batches == 1 => "Cancel 1 submitted batch".to_owned(),
            Lang::En => format!("Cancel {n} submitted batches"),
            Lang::Ja => format!("送信済みバッチ {n} 件を取消"),
            Lang::Zh => format!("取消已提交的批次 {n} 个"),
        });
    }
    if jobs.unverified_batches > 0 {
        let n = count(jobs.unverified_batches);
        lines.push(match lang {
            Lang::Ko => format!("주인 미확인 배치 {n} · 취소 안 함"),
            Lang::En => format!("Unverified batches left running: {n}"),
            Lang::Ja => format!("所有者未確認のバッチ {n} · 取り消さず"),
            Lang::Zh => format!("未确认归属的批次 {n} · 不取消"),
        });
    }
    if jobs.pending_submissions > 0 {
        let n = count(jobs.pending_submissions);
        lines.push(match lang {
            Lang::Ko => format!("제출 응답 없음 {n}건 · 내 배치로 확인되면 취소"),
            Lang::En => format!("Submissions to look up: {n} · cancel only if verified"),
            Lang::Ja => format!("送信結果未確認 {n} 件 · 自分のバッチのみ取消"),
            Lang::Zh => format!("提交结果待确认 {n} 个 · 仅取消已确认归属的批次"),
        });
    }
    if let (1.., Some(site)) = (jobs.published, jobs.site) {
        let n = count(jobs.published);
        lines.push(match lang {
            Lang::Ko => format!("{site}에 올림 {n}"),
            Lang::En => format!("{n} published to {site}"),
            Lang::Ja => format!("{site} に公開済み {n}"),
            Lang::Zh => format!("已发布到 {site} {n}"),
        });
    }
    if let Some(bytes) = jobs.bytes {
        let size = size(bytes);
        lines.push(match lang {
            Lang::Ko => format!("용량 {size}"),
            Lang::En => format!("{size} on disk"),
            Lang::Ja => format!("容量 {size}"),
            Lang::Zh => format!("占用 {size}"),
        });
    }
    (title, lines.join("\n"))
}

/// What a call to `model` costs: nothing on the person's own machine, a
/// plan, list prices per million tokens, or unknown.
pub(crate) fn price(lang: Lang, model: &Model) -> String {
    if is_local_provider(&model.provider) {
        return lang
            .pick(["로컬 · $0", "Local · $0", "ローカル · $0", "本地 · $0"])
            .into();
    }
    if is_plan(model) {
        let names = if model.provider == claude_code::PROVIDER {
            [
                "Claude 요금제",
                "Claude plan",
                "Claude プラン",
                "Claude 套餐",
            ]
        } else {
            [
                "ChatGPT 요금제",
                "ChatGPT plan",
                "ChatGPT プラン",
                "ChatGPT 套餐",
            ]
        };
        return lang.pick(names).into();
    }
    if free_api(model) {
        return lang
            .pick([
                "무료 API · $0",
                "Free API · $0",
                "無料 API · $0",
                "免费 API · $0",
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

/// A size in decimal units with at most one decimal: 812 B, 4.2 kB, 12 MB.
pub(crate) fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        // 999.96 kB would print as 1000 kB.
        if value < 999.95 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    let text = format!("{value:.1}");
    format!(
        "{} {unit}",
        text.trim_end_matches('0').trim_end_matches('.')
    )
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

    #[test]
    fn deleting_jobs_asks_with_counts_by_state_the_published_ones_and_the_size() {
        let jobs = JobsToDelete {
            paused: 2,
            completed: 1,
            cancelled: 0,
            published: 1,
            site: Some("moru.gg"),
            bytes: Some(12_400_000),
            confirmed_batches: 0,
            unverified_batches: 0,
            pending_submissions: 0,
        };
        assert_eq!(
            delete_jobs(Lang::Ko, &jobs),
            (
                "작업 삭제",
                "작업 3개를 지울까요?\n일시정지 2 · 완료 1\nmoru.gg에 올림 1\n용량 12.4 MB".into()
            )
        );
        assert_eq!(
            delete_jobs(Lang::En, &jobs).1,
            "Delete 3 jobs?\n2 paused · 1 completed\n1 published to moru.gg\n12.4 MB on disk"
        );
        assert_eq!(
            delete_jobs(Lang::Ja, &jobs).1,
            "作業 3 件を削除しますか？\n一時停止 2 · 完了 1\nmoru.gg に公開済み 1\n容量 12.4 MB"
        );
        assert_eq!(
            delete_jobs(Lang::Zh, &jobs).1,
            "删除 3 个任务吗？\n已暂停 2 · 已完成 1\n已发布到 moru.gg 1\n占用 12.4 MB"
        );
        // Nothing published and a size too slow to count leave their lines out.
        let one = JobsToDelete {
            paused: 0,
            completed: 0,
            cancelled: 1,
            published: 0,
            site: Some("moru.gg"),
            bytes: None,
            confirmed_batches: 2,
            unverified_batches: 0,
            pending_submissions: 0,
        };
        // Batches still out are counted; deleting cancels them.
        assert_eq!(
            delete_jobs(Lang::En, &one).1,
            "Delete 1 job?\n1 cancelled\nCancel 2 submitted batches"
        );
        assert_eq!(
            delete_jobs(Lang::Ko, &one).1,
            "작업 1개를 지울까요?\n중지 1\n제출된 배치 2개 취소"
        );
        assert!(
            delete_jobs(Lang::Ja, &one)
                .1
                .ends_with("送信済みバッチ 2 件を取消")
        );
        assert!(
            delete_jobs(Lang::Zh, &one)
                .1
                .ends_with("取消已提交的批次 2 个")
        );
        assert_eq!(size(0), "0 B");
        assert_eq!(size(812), "812 B");
        assert_eq!(size(1_000), "1 kB");
        assert_eq!(size(4_210), "4.2 kB");
        assert_eq!(size(999_960), "1 MB");
        assert_eq!(size(12_400_000), "12.4 MB");
        assert_eq!(size(3_060_000_000), "3.1 GB");
    }
}
