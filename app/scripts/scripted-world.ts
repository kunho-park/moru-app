// A model and moru.gg for the headless app, so every screen can be seen without an account:
//   bun app/scripts/scripted-world.ts          (DELAY=1500 makes each answer take that long)
//   bun app/scripts/dev-bridge.ts <moru-workbench-host> <pack> --model-origin http://127.0.0.1:5290 --web-origin http://127.0.0.1:5292
//   (cd app && MORU_DEV_BRIDGE=http://127.0.0.1:5191 bun run dev)
// The model repeats each line with a word before it, its reviewer corrects every fourth, and `curl 127.0.0.1:5290/limit`
// uses its quota up until `/limit?off`.
let limited = false;
const slow = Number(process.env.DELAY ?? 0);
const rowsOf = (user: string) => user.split('\n').flatMap(line => { const m = /^(\d[\d.]*) (?:\[[^\]]*\] )?(".*")$/.exec(line); try { return m ? [[m[1]!, JSON.parse(m[2]!) as string] as const] : []; } catch { return []; } });
function answer(_system: string, user: string): string {
  const wanted = user.split('\n').at(-1) ?? '';
  const rows = rowsOf(user);
  if (wanted.startsWith('Translate ') || wanted.startsWith('These rows are translated')) return JSON.stringify(Object.fromEntries(rows.map(([id, source]) => [id, source.includes('Moon Dust') ? '달 가루 \\u12' : `번역 ${source}`])));
  if (wanted.startsWith('Correct what')) return JSON.stringify({ rows: Object.fromEntries(rows.filter((_, n) => n % 4 === 1).map(([id, source]) => [id, { kind: 'style', text: `검수한 ${source}`, why: '말투' }])), names: [] });
  return JSON.stringify({ about: '작은 모드팩' });
}
Bun.serve({ hostname: '127.0.0.1', port: 5290, idleTimeout: 0, async fetch(request) {
  const url = new URL(request.url);
  if (url.pathname === '/limit') { limited = url.search !== '?off'; return new Response(String(limited)); }
  if (url.pathname === '/v1/models') return Response.json({ object: 'list', data: [{ id: 'echo', object: 'model' }] });
  if (url.pathname === '/api/tags') return Response.json({ models: [{ name: 'echo', model: 'echo' }] });
  if (request.method !== 'POST') return new Response('{}', { status: 404 });
  const body: any = await request.json();
  if (limited) return Response.json({ error: { message: 'You have hit your usage limit. Try again in 180 min.' } }, { status: 429 });
  if (slow) await Bun.sleep(slow);
  const text = (m: any) => typeof m.content === 'string' ? m.content : m.content.map((p: any) => p.text ?? '').join('');
  const content = answer(text(body.messages[0]), text(body.messages.at(-1)));
  console.log(new Date().toISOString().slice(11, 19), url.pathname, text(body.messages[0]).slice(0, 34), content.length);
  if (url.pathname === '/api/chat') return new Response(JSON.stringify({ model: 'echo', message: { role: 'assistant', content }, done: true, done_reason: 'stop', prompt_eval_count: 10, eval_count: 5 }) + '\n', { headers: { 'Content-Type': 'application/x-ndjson' } });
  const chunk = (delta: object, finish: string | null) => `data: ${JSON.stringify({ id: 'x', object: 'chat.completion.chunk', model: 'echo', choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`;
  return new Response(chunk({ role: 'assistant', content }, null) + chunk({}, 'stop') + 'data: [DONE]\n\n', { headers: { 'Content-Type': 'text/event-stream' } });
} });
// moru.gg as an upload meets it.
let registered = 0;
Bun.serve({ hostname: '127.0.0.1', port: 5292, async fetch(request) {
  const url = new URL(request.url); const home = 'http://127.0.0.1:5292/';
  console.log('site', request.method, url.pathname);
  if (url.pathname === '/api/upload-url') { const { files } = await request.json() as any; return Response.json({ uploads: files.map((file: any) => { const key = `translations/11111111-1111-4111-8111-111111111111/${file.kind === 'moru_lock' ? 'moru.lock' : `${file.kind}.zip`}`; return { kind: file.kind, url: `${home}files/${key}`, object_key: key }; }) }); }
  if (request.method === 'PUT') { await request.arrayBuffer(); return new Response('null'); }
  if (url.pathname.includes('compatible')) return Response.json({ candidates: [] });
  if (url.pathname === '/api/translations') { registered++; console.log('registered', registered); return Response.json({ pack_id: 'fixture-pack', url: `${home}ko/pack/fixture-pack` }, { status: 201 }); }
  return Response.json({ error: 'Not found' }, { status: 404 });
} });
console.log('ready');
