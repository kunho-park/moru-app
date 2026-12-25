//! The two things a person is told of while they look elsewhere, once each:
//! a translation is done, or it waits for something only they can do.

use super::after::{AfterView, Hold, StepView};
use super::keeper::Need;
use super::*;
use crate::prompts::Lang;

impl Workbench {
    /// The name a person knows the job by.
    fn known_as(&self, job: &JobDir) -> String {
        let place = self.job_locations(job);
        place
            .display_name
            .or_else(|| place.instance.and_then(|instance| instance.name))
            .or_else(|| {
                let folder = Path::new(&job.record.modpack).file_name()?;
                Some(folder.to_string_lossy().into_owned())
            })
            .unwrap_or_default()
    }

    fn notify(&self, job: &JobDir, title: &str, body: String) {
        if !self.settings().notify {
            return;
        }
        let body = [self.known_as(job), body]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        self.0.shell.notify(title, &body, &job.record.id);
    }

    /// What the tray icon's menu offers: the window back, and an end.
    pub fn tray_words(&self) -> [&'static str; 2] {
        let lang = Lang::of(&self.settings().ui_locale);
        [
            ["열기", "Open", "開く", "打开"],
            ["끝내기", "Quit", "終了", "退出"],
        ]
        .map(|words| lang.pick(words))
    }

    /// The window closed while `id` goes on. Said the first time only, where
    /// the person looks now.
    pub fn tell_background(&self, id: &str) {
        if lock(&self.0.preferences).told_background {
            return;
        }
        let told = self.change_preferences(|saved| {
            saved.told_background = true;
            Ok(())
        });
        if let Err(error) = told {
            moru_core::warn!("that jobs go on without the window is told again: {error}");
        }
        let lang = Lang::of(&self.settings().ui_locale);
        let title = lang.pick([
            "창을 닫아도 번역은 계속돼요",
            "Still translating",
            "ウィンドウを閉じても翻訳は続きます",
            "关闭窗口后翻译仍在继续",
        ]);
        let place = if cfg!(target_os = "macos") {
            [
                "메뉴 막대의 moru · 열기 · 끝내기",
                "moru in the menu bar · Open · Quit",
                "メニューバーの moru · 開く · 終了",
                "菜单栏中的 moru · 打开 · 退出",
            ]
        } else {
            [
                "알림 영역의 moru · 열기 · 끝내기",
                "moru in the notification area · Open · Quit",
                "通知領域の moru · 開く · 終了",
                "通知区域中的 moru · 打开 · 退出",
            ]
        };
        self.0.shell.notify(title, lang.pick(place), id);
    }

    pub(super) fn notify_finished(&self, job: &JobDir, after: &AfterView) {
        let lang = Lang::of(&self.settings().ui_locale);
        let map = job.record.options.map;
        let title = lang.pick([
            "번역이 끝났어요",
            "Translation finished",
            "翻訳が終わりました",
            "翻译完成",
        ]);
        let facts = [placed(lang, &after.place, map), shared(lang, &after.share)];
        let body = facts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        self.notify(job, title, body);
    }

    pub(super) fn notify_need(&self, job: &JobDir, what: Need) {
        let lang = Lang::of(&self.settings().ui_locale);
        let title = lang.pick([
            "번역이 멈췄어요",
            "Translation stopped",
            "翻訳が止まりました",
            "翻译已停止",
        ]);
        self.notify(job, title, lang.pick(need(what)).to_owned());
    }
}

/// What became of the game or the map's copy, when it was asked for.
fn placed(lang: Lang, step: &StepView, map: bool) -> Option<&'static str> {
    let words = match (step.state, step.hold) {
        ("off", _) => return None,
        ("done", _) if map => ["번역본 저장됨", "Copy saved", "翻訳版を保存", "已保存译本"],
        ("done", _) => [
            "게임에 넣었어요",
            "In the game",
            "ゲームに適用済み",
            "已放入游戏",
        ],
        ("waiting", Some(Hold::Game)) => [
            "게임을 끄면 넣어요",
            "Goes in when the game closes",
            "ゲームを閉じると適用",
            "关闭游戏后放入",
        ],
        ("waiting", Some(Hold::GameUnsure)) => [
            "게임을 껐는지 확인해 주세요",
            "Is the game closed?",
            "ゲームを閉じたか確認",
            "请确认已关闭游戏",
        ],
        ("waiting", Some(Hold::Folder)) => [
            "게임 폴더를 찾지 못했어요",
            "Game folder not found",
            "ゲームフォルダーなし",
            "找不到游戏文件夹",
        ],
        _ => [
            "게임에 넣지 못했어요",
            "Not in the game",
            "ゲームに適用できず",
            "未能放入游戏",
        ],
    };
    Some(lang.pick(words))
}

fn shared(lang: Lang, step: &StepView) -> Option<&'static str> {
    let words = match (step.state, step.hold) {
        ("off", _) => return None,
        ("done", _) => ["공유했어요", "Shared", "共有済み", "已分享"],
        ("waiting", Some(Hold::Name)) => [
            "공유할 이름을 정해 주세요",
            "Needs a name to share",
            "共有には名前が必要",
            "分享需要名称",
        ],
        ("waiting", _) => [
            "연결되면 공유해요",
            "Shares when back online",
            "接続後に共有",
            "联网后分享",
        ],
        _ => ["공유하지 못했어요", "Not shared", "共有できず", "未能分享"],
    };
    Some(lang.pick(words))
}

fn need(what: Need) -> [&'static str; 4] {
    match what {
        Need::Approval => [
            "이어서 하려면 금액을 확인해 주세요",
            "Check the price to go on",
            "続けるには金額を確認",
            "继续前请确认费用",
        ],
        Need::Budget => [
            "쓰기로 한 금액에 닿았어요",
            "Spending limit reached",
            "上限額に到達",
            "已达花费上限",
        ],
        Need::Credit => [
            "AI 계정의 크레딧이 떨어졌어요",
            "The AI account is out of credit",
            "AI アカウントの残高不足",
            "AI 账户余额不足",
        ],
        Need::SignIn => [
            "AI에 다시 로그인해 주세요",
            "Sign in to the AI again",
            "AI に再ログインしてください",
            "请重新登录 AI",
        ],
        Need::Model => [
            "AI 모델을 다시 골라 주세요",
            "Choose another AI model",
            "AI モデルを選び直してください",
            "请重新选择 AI 模型",
        ],
        Need::Folder => [
            "모드팩 폴더를 찾지 못했어요",
            "Pack folder not found",
            "Modpack フォルダーなし",
            "找不到整合包文件夹",
        ],
        Need::MapPack => [
            "맵의 리소스팩을 찾지 못했어요",
            "The map's resource pack was not found",
            "マップのリソースパックなし",
            "找不到地图的资源包",
        ],
        Need::Version => [
            "모드팩 버전이 바뀌었어요",
            "The pack's version changed",
            "Modpack のバージョンが変わりました",
            "整合包版本已变",
        ],
        Need::Nothing => [
            "번역할 문장이 없어요",
            "Nothing to translate",
            "翻訳する文がありません",
            "没有可翻译的内容",
        ],
        Need::Batch => [
            "AI가 묶음 요청을 거절했어요",
            "The AI refused the batch",
            "AI がバッチを拒否",
            "AI 拒绝了批量请求",
        ],
        Need::Disk => [
            "디스크에 저장하지 못했어요",
            "Could not write to the disk",
            "ディスクに保存できず",
            "无法写入磁盘",
        ],
        Need::Trouble => [
            "여러 번 실패했어요",
            "Failed several times",
            "何度も失敗しました",
            "多次失败",
        ],
    }
}
