import type { MapPicture } from './ipc';

// Dev-only inline stand-in pictures for DevGallery: two small Minecraft map-art signs
// with two lines of text each, rendered synchronously onto an offscreen canvas.

type SignSpec = {
  width: number;
  height: number;
  bg: string;
  trim: string;
  inner: string;
  titleColor: string;
  subColor: string;
  accent: string;
  titleSize: number;
  subSize: number;
  transparentMargin?: boolean;
};

const bannerSpec: SignSpec = {
  width: 256,
  height: 128,
  bg: '#2c4499',
  trim: '#1d2d66',
  inner: '#3a57bd',
  titleColor: '#ffffff',
  subColor: '#f5dc82',
  accent: '#6f8ce6',
  titleSize: 34,
  subSize: 18,
};

const plaqueSpec: SignSpec = {
  width: 128,
  height: 128,
  bg: '#6d304d',
  trim: '#4a1d33',
  inner: '#823b5d',
  titleColor: '#ffffff',
  subColor: '#f2d9e4',
  accent: '#d9a441',
  titleSize: 20,
  subSize: 14,
  transparentMargin: true,
};

function drawSign(spec: SignSpec, top: string, bottom: string): string {
  if (typeof document === 'undefined') return 'data:image/png;base64,';
  const canvas = document.createElement('canvas');
  canvas.width = spec.width;
  canvas.height = spec.height;
  const ctx = canvas.getContext('2d');
  if (!ctx) return 'data:image/png;base64,';
  ctx.imageSmoothingEnabled = false;

  const pad = spec.transparentMargin ? 8 : 0;
  const x = pad;
  const y = pad;
  const w = spec.width - pad * 2;
  const h = spec.height - pad * 2;

  ctx.fillStyle = spec.trim;
  ctx.fillRect(x, y, w, h);
  ctx.fillStyle = spec.bg;
  ctx.fillRect(x + 4, y + 4, w - 8, h - 8);
  ctx.fillStyle = spec.inner;
  ctx.fillRect(x + 8, y + 8, w - 16, 4);
  ctx.fillStyle = spec.accent;
  ctx.fillRect(x + 12, y + h - 14, w - 24, 3);

  // Corner bolts for crisp pixel texture feel.
  ctx.fillStyle = spec.trim;
  for (const bx of [x + 8, x + w - 12]) {
    for (const by of [y + 8, y + h - 12]) {
      ctx.fillRect(bx, by, 4, 4);
    }
  }

  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  const cx = Math.round(spec.width / 2);

  // Shadow + main top line
  ctx.font = `700 ${spec.titleSize}px "Pretendard Variable", Pretendard, system-ui, sans-serif`;
  ctx.fillStyle = spec.trim;
  ctx.fillText(top, cx + 2, Math.round(spec.height * 0.41) + 2, w - 20);
  ctx.fillStyle = spec.titleColor;
  ctx.fillText(top, cx, Math.round(spec.height * 0.41), w - 20);

  // Shadow + secondary line
  ctx.font = `600 ${spec.subSize}px "Pretendard Variable", Pretendard, system-ui, sans-serif`;
  ctx.fillStyle = spec.trim;
  ctx.fillText(bottom, cx + 1, Math.round(spec.height * 0.72) + 1, w - 20);
  ctx.fillStyle = spec.subColor;
  ctx.fillText(bottom, cx, Math.round(spec.height * 0.72), w - 20);

  return canvas.toDataURL('image/png');
}

export function sampleBannerPicture(
  topAfter = '레벨 1',
  bottomAfter = '건너뛰세요',
  left: [string, string][] = [],
): MapPicture {
  const before = drawSign(bannerSpec, 'LEVEL 1', 'JUMP ACROSS');
  const after = topAfter || bottomAfter ? drawSign(bannerSpec, topAfter || 'LEVEL 1', bottomAfter || 'JUMP ACROSS') : null;
  return {
    width: bannerSpec.width,
    height: bannerSpec.height,
    about: 'blue parkour level sign',
    before,
    after,
    left,
  };
}

export function samplePlaquePicture(
  topAfter: string | null = '북쪽 성문',
  bottomAfter: string | null = '체크포인트',
  left: [string, string][] = [],
): MapPicture {
  const before = drawSign(plaqueSpec, 'NORTH GATE', 'CHECKPOINT');
  const after = topAfter !== null || bottomAfter !== null
    ? drawSign(plaqueSpec, topAfter ?? 'NORTH GATE', bottomAfter ?? 'CHECKPOINT')
    : null;
  return {
    width: plaqueSpec.width,
    height: plaqueSpec.height,
    about: 'gate checkpoint notice plaque',
    before,
    after,
    left,
  };
}
