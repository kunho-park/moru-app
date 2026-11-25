import type { Locale } from './ipc';

const accountText = {
  ko: {
    communityUse: 'moru.gg에 올린 번역팩에 내 이름 표시',
    connected: '연결됨',
    discordCancel: '디스코드 로그인 취소',
    discordSignInError: '디스코드 로그인을 마치지 못했어요.',
    discordSignOutError: '로그아웃하지 못했어요.',
    discordCommunityError: '디스코드 서버를 열지 못했어요.',
    signingOut: '로그아웃 중',
    chatGptBrowser: '브라우저에서 허용 대기',
    chatGptPending: 'ChatGPT 로그인 진행 중',
    chatGptCancelling: 'ChatGPT 로그인 취소 중',
  },
  en: {
    communityUse: 'Show your name on packs you publish to moru.gg',
    connected: 'Connected',
    discordCancel: 'Cancel Discord sign-in',
    discordSignInError: 'Could not finish signing in with Discord.',
    discordSignOutError: 'Could not sign out.',
    discordCommunityError: 'Could not open the Discord server.',
    signingOut: 'Signing out',
    chatGptBrowser: 'Waiting for approval in the browser',
    chatGptPending: 'ChatGPT sign-in in progress',
    chatGptCancelling: 'Cancelling ChatGPT sign-in',
  },
  ja: {
    communityUse: 'moru.gg で公開した翻訳パックに名前を表示',
    connected: '接続済み',
    discordCancel: 'Discord のログインを取り消す',
    discordSignInError: 'Discord のログインを完了できませんでした。',
    discordSignOutError: 'ログアウトできませんでした。',
    discordCommunityError: 'Discord サーバーを開けませんでした。',
    signingOut: 'ログアウト中',
    chatGptBrowser: 'ブラウザでの許可待ち',
    chatGptPending: 'ChatGPT にログイン中',
    chatGptCancelling: 'ChatGPT のログインを取り消し中',
  },
  'zh-CN': {
    communityUse: '在你发布到 moru.gg 的翻译包上显示你的名字',
    connected: '已连接',
    discordCancel: '取消 Discord 登录',
    discordSignInError: '未能完成 Discord 登录。',
    discordSignOutError: '未能退出登录。',
    discordCommunityError: '无法打开 Discord 服务器。',
    signingOut: '正在退出登录',
    chatGptBrowser: '等待在浏览器中授权',
    chatGptPending: '正在登录 ChatGPT',
    chatGptCancelling: '正在取消 ChatGPT 登录',
  },
} satisfies Record<Locale, Record<string, string>>;

export function accountCopy(locale: Locale) { return accountText[locale]; }
