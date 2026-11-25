import type { Locale } from './ipc';

type SetupCopy = {
  welcome: string;
  community: string;
  optional: string;
  skipSignIn: string;
  continueToModels: string;
  connection: string;
  completedStep: string;
};

export const setupCopy = {
  ko: {
    welcome: '모루 번역 작업대',
    community: 'moru.gg 계정',
    optional: '선택 사항',
    skipSignIn: '로그인 없이 계속',
    continueToModels: 'AI 연결로 계속',
    connection: 'AI 연결',
    completedStep: '완료',
  },
  en: {
    welcome: 'The moru workbench',
    community: 'moru.gg account',
    optional: 'Optional',
    skipSignIn: 'Continue without signing in',
    continueToModels: 'Continue to AI setup',
    connection: 'AI connection',
    completedStep: 'Complete',
  },
  ja: {
    welcome: 'moru 翻訳ワークベンチ',
    community: 'moru.gg アカウント',
    optional: '任意',
    skipSignIn: 'ログインせずに続ける',
    continueToModels: 'AI の接続設定へ',
    connection: 'AI の接続',
    completedStep: '完了',
  },
  'zh-CN': {
    welcome: 'moru 翻译工作台',
    community: 'moru.gg 账户',
    optional: '可选',
    skipSignIn: '不登录，继续设置',
    continueToModels: '继续设置 AI 连接',
    connection: 'AI 连接',
    completedStep: '完成',
  },
} satisfies Record<Locale, SetupCopy>;
