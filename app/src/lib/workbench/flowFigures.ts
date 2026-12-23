import type { Locale } from './ipc';

/** `[low, high]`; the same twice when nothing is unsure about it. */
export type Range = readonly [number, number];

// Providers bill in US dollars. A person reads their own currency first, which is only ever an estimate: the rates are the
// ones of December 2026, and the dollars beside it are exact.
const currency: Record<Locale, { rate: number; coin: number; before: string; after: string }> = {
  ko: { rate: 1340, coin: 1, before: '', after: '원' },
  en: { rate: 1, coin: 0.01, before: '$', after: '' },
  ja: { rate: 162, coin: 1, before: '', after: '円' },
  'zh-CN': { rate: 6.7, coin: 0.1, before: '¥', after: '' },
};
const words: Record<Locale, { about: string; under: string; to: string }> = {
  ko: { about: '약 {n}', under: '{n} 미만', to: '~' },
  en: { about: '~{n}', under: 'under {n}', to: '–' },
  ja: { about: '約{n}', under: '{n}未満', to: '～' },
  'zh-CN': { about: '约{n}', under: '不到{n}', to: '-' },
};

/** US dollars to the cent, or as far as a smaller amount goes. */
export function usd(value: number): string {
  const digits = value > 0 && value < 0.01 ? Math.min(6, 1 - Math.floor(Math.log10(value))) : 2;
  return `$${value.toLocaleString('en', { minimumFractionDigits: digits, maximumFractionDigits: digits })}`;
}

/** What `amount` US dollars are: `about` in the reader's own currency, `usd` to the cent. */
export function price(amount: number | Range, locale: Locale): { about: string; usd: string } {
  const [low, high] = typeof amount === 'number' ? [amount, amount] : amount;
  const { rate, coin, before, after } = currency[locale];
  const { about, under, to } = words[locale];
  // Two figures say enough, and nothing is said of less than the smallest coin.
  const figure = (value: number) => {
    const step = Math.max(coin, 10 ** (Math.floor(Math.log10(value)) - 1));
    const digits = coin < 1 && value < 10 ? 2 : 0;
    return (Math.round(value / step) * step).toLocaleString(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits });
  };
  const exact = usd(low) === usd(high) ? usd(high) : `${usd(low)}–${usd(high).slice(1)}`;
  if (high <= 0) return { about: `${before}0${after}`, usd: exact };
  if (high * rate < coin) return { about: under.replace('{n}', `${before}${coin}${after}`), usd: exact };
  const [from, until] = [figure(Math.max(low * rate, coin)), figure(high * rate)];
  return { about: about.replace('{n}', `${before}${from === until ? until : from + to + until}${after}`), usd: exact };
}

/** How long something takes, `[low, high]` minutes: whole minutes, five at a time from half an hour, then half hours. */
export function duration(minutes: Range, locale: Locale): string {
  const [low, high] = minutes.map(value => {
    const step = value < 30 ? 1 : value < 120 ? 5 : 30;
    return Math.max(1, Math.round(value / step) * step);
  }) as [number, number];
  const unit = (kind: 'hour' | 'minute') => new Intl.NumberFormat(locale, { style: 'unit', unit: kind, unitDisplay: 'short' });
  const single = (value: number) => {
    const [hours, rest] = [Math.floor(value / 60), value % 60];
    return [...hours ? [unit('hour').format(hours)] : [], ...rest || !hours ? [unit('minute').format(rest)] : []].join(' ');
  };
  // A range within one unit names it once.
  const span = low === high ? single(high)
    : high < 60 ? unit('minute').formatRange(low, high)
      : low % 60 === 0 && high % 60 === 0 ? unit('hour').formatRange(low / 60, high / 60)
        : single(low) + words[locale].to + single(high);
  return words[locale].about.replace('{n}', span);
}
