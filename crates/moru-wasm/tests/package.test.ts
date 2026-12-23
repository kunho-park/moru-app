// The package scripts/build-wasm.sh makes, against the moru command: the same
// patch gives the same map, byte for byte.
//
//   bun test crates/moru-wasm
//
// It builds both first. WASM_PACKAGE names a package that is there already.
import { afterAll, beforeAll, expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { crc32, deflateRawSync, gunzipSync, gzipSync } from 'node:zlib';

const root = resolve(import.meta.dir, '../../..');
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const work = mkdtempSync(join(tmpdir(), 'moru-wasm-'));
const at = (name: string) => join(work, name);
const bytes = (path: string) => new Uint8Array(readFileSync(path));

type File = [name: string, data: Uint8Array];
type Moru = typeof import('../../../target/wasm-package/moru');

let moru: Moru;
let games: string;

function run(command: string, ...args: string[]): string {
	const done = Bun.spawnSync([command, ...args], { cwd: root, stderr: 'pipe' });
	const said = done.stdout.toString();
	// A translation with a few failed rows is one, too.
	if (!done.success && !said) throw new Error(`${command} ${args.join(' ')}\n${done.stderr}`);
	return said;
}
const cli = (...args: string[]) => JSON.parse(run(join(target, 'debug/moru'), ...args));

function zip(files: File[], packed = true): Uint8Array<ArrayBuffer> {
	const parts: Buffer[] = [], list: Buffer[] = [];
	let place = 0;
	for (const [file, data] of files) {
		const name = Buffer.from(file), body = packed ? deflateRawSync(data) : Buffer.from(data);
		// From the version it needs to the length of its extra field.
		const about = Buffer.alloc(26);
		about.writeUInt16LE(20, 0);
		about.writeUInt16LE(packed ? 8 : 0, 4);
		about.writeUInt32LE(0x58210000, 6);
		about.writeUInt32LE(crc32(data), 10);
		about.writeUInt32LE(body.length, 14);
		about.writeUInt32LE(data.length, 18);
		about.writeUInt16LE(name.length, 22);
		const end = Buffer.alloc(14);
		end.writeUInt32LE(place, 10);
		parts.push(Buffer.from('PK\x03\x04'), about, name, body);
		list.push(Buffer.from('PK\x01\x02\x14\x00'), about, end, name);
		place += 30 + name.length + body.length;
	}
	const listed = Buffer.concat(list), end = Buffer.alloc(22);
	end.write('PK\x05\x06');
	end.writeUInt16LE(files.length, 8);
	end.writeUInt16LE(files.length, 10);
	end.writeUInt32LE(listed.length, 12);
	end.writeUInt32LE(place, 16);
	return new Uint8Array(Buffer.concat([...parts, listed, end]));
}

function files(folder: string): File[] {
	const names = readdirSync(folder, { recursive: true }) as string[];
	const found = names.filter((name) => statSync(join(folder, name)).isFile()).sort();
	return found.map((name) => [name.replaceAll('\\', '/'), bytes(join(folder, name))]);
}

/** The `level.dat` of a world that says nothing but its name. */
function level(name: string): Uint8Array {
	const named = (type: number, key: string) => [Buffer.from([type, 0, key.length]), Buffer.from(key)];
	const int = (key: string, value: number) => {
		const four = Buffer.alloc(4);
		four.writeInt32BE(value);
		return [...named(3, key), four];
	};
	const data = [...int('version', 19133), ...int('DataVersion', 3465), ...named(8, 'LevelName'), Buffer.from([0, name.length]), Buffer.from(name)];
	return gzipSync(Buffer.concat([Buffer.from([10, 0, 0]), ...named(10, 'Data'), ...data, Buffer.from([0, 0])]));
}

/** A file as a page gets it, for the reader that only browsers have. */
class Picked extends Blob {
	constructor(readonly held: Uint8Array) { super(); }
	override get size() { return this.held.length; }
	override slice(from = 0, to = this.held.length) { return new Picked(this.held.subarray(from, to)); }
}
let reads = 0;
Object.assign(globalThis, {
	FileReaderSync: class {
		readAsArrayBuffer(file: Picked) {
			reads++;
			return file.held.slice().buffer;
		}
	}
});

let patch: Uint8Array;
const worlds: Record<string, Uint8Array<ArrayBuffer>> = {};

beforeAll(() => {
	const folder = process.env.WASM_PACKAGE ?? join(target, 'wasm-package');
	if (!process.env.WASM_PACKAGE) run('bash', 'scripts/build-wasm.sh', folder);
	run('cargo', 'build', '--locked', '-p', 'moru-cli');
	moru = require(join(folder, 'moru.js'));
	moru.initSync({ module: bytes(join(folder, 'moru_bg.wasm')) });
	games = join(folder, 'lang');

	run(join(target, 'debug/moru'), 'bench', 'make-map', at('world'), '--regions', '2', '--chunks', '40');
	const world = files(at('world'));
	// The map's own resource pack: two lines of the game's and one that isn't, an ending, and a font without Korean letters.
	const lines = { 'block.minecraft.stone': 'Stone', 'item.minecraft.stick': 'Wand of Ruin', 'item.minecraft.bow': 'Bow' };
	const letters = { type: 'bitmap', file: 'ruins:font/runes.png', height: 8, ascent: 7, chars: ['ABCDEFGHIJKLM', 'NOPQRSTUVWXYZ'] };
	const text = (name: string, value: unknown): File => [name, Buffer.from(typeof value === 'string' ? value : JSON.stringify(value))];
	const pack = zip([
		text('pack.mcmeta', { pack: { pack_format: 15, description: 'The ruins of an old castle' } }),
		text('assets/minecraft/lang/en_us.json', lines),
		text('assets/minecraft/texts/end.txt', '§3What did you see down there?\n\n§2Only the ruins.\n'),
		text('assets/ruins/font/runes.json', { providers: [letters] })
	], false);
	worlds.folder = zip([...world, ['resources.zip', pack] as File].map(([name, data]) => [`Ruins/${name}`, data]));
	worlds.top = zip([...world, ['resources.zip', pack]], false);
	worlds.inside = zip([['Read me.txt', Buffer.from('Have fun')], ['Ruins.zip', worlds.folder]]);
	for (const [name, map] of Object.entries(worlds)) writeFileSync(at(`${name}.zip`), map);

	writeFileSync(at('echo.json'), '{"then":"echo"}');
	const data = ['--data-dir', at('data')];
	const job = cli('translate', at('folder.zip'), '--target', 'ko_kr', '--model', 'test/echo', '--offline', '--mock', at('echo.json'), ...data);
	cli('map', 'patch', job.job, ...data, '-o', at('ruins.moru-map'));
	patch = bytes(at('ruins.moru-map'));
}, 900_000);

afterAll(() => rmSync(work, { recursive: true, force: true }));

const game = (locale: string) => readFileSync(join(games, `${locale}.json`), 'utf8');

/** What a page sees when it doesn't work. */
function trouble(act: () => unknown): string {
	try {
		act();
	} catch (error) {
		return (error as { kind?: string }).kind ?? String(error);
	}
	return 'none';
}

for (const shape of ['folder', 'top', 'inside']) {
	test(`a map with its world ${shape} becomes the one moru makes`, async () => {
		const map = worlds[shape]!, copy = `Ruins-${shape}`;
		const native = cli('map', 'apply', at(`${shape}.zip`), at('ruins.moru-map'), '-o', at(`${copy}.zip`));
		const steps = new Map<string, [done: number, of: number]>();
		const made = moru.apply(map, patch, copy, (step, done, of) => void steps.set(step, [done, of]), game);
		const saved = Buffer.from(await made.zip.arrayBuffer());
		expect(saved.equals(readFileSync(at(`${copy}.zip`)))).toBe(true);
		// The letters its font lacks are the game's now; in this one nothing is compressed.
		if (shape === 'top') expect(saved.includes('minecraft:include/unifont')).toBe(true);
		expect(made.zip.type).toBe('application/zip');
		expect(made).toMatchObject({ same: true, written: moru.describe(patch).rows, missing: native.missing });
		expect([...steps.keys()]).toEqual(['read', 'translate', 'write']);
		for (const [done, of] of steps.values()) expect(done).toBe(of);
	});
}

test('a picked file is read in pieces and gives the same map', async () => {
	reads = 0;
	const picked = moru.apply(new Picked(worlds.folder!), patch, 'Ruins', () => {}, game);
	const held = moru.apply(worlds.folder!, patch, 'Ruins', () => {}, game);
	expect(Buffer.from(await picked.zip.arrayBuffer()).equals(Buffer.from(await held.zip.arrayBuffer()))).toBe(true);
	expect(reads).toBeGreaterThan(1);
	expect(moru.fingerprint(new Picked(worlds.top!))).toBe(moru.fingerprint(worlds.folder!));
});

test('a patch says what it is for', () => {
	const inside = JSON.parse(gunzipSync(patch).toString());
	expect(moru.describe(patch)).toEqual({
		map: inside.map, version: inside.release ?? null, source: 'en_us', target: 'ko_kr',
		rows: inside.rows.filter((row: { text?: string }) => row.text !== undefined).length
	});
	expect(moru.fingerprint(worlds.folder!)).toBe(inside.fingerprint);
});

test('the lines of the game count as missing only when nobody has them', () => {
	const missing = (ask?: typeof game) => moru.apply(worlds.folder!, patch, 'Ruins', () => {}, ask).missing;
	expect(missing()).toBe(missing(game) + 2);
});

test('another version gets what fits, another map nothing', () => {
	const world = files(at('world'));
	const fewer = zip(world.filter(([name]) => !name.includes('entities/')));
	const made = moru.apply(fewer, patch, 'Ruins', () => {}, game);
	expect(made.same).toBe(false);
	expect(made.written).toBeGreaterThan(0);
	expect(made.written).toBeLessThan(moru.describe(patch).rows);
	const other = zip([['level.dat', level('Elsewhere')]]);
	expect(trouble(() => moru.apply(other, patch, 'Other', () => {}))).toBe('another-map');
});

test('what can\'t be used has a kind', () => {
	const applied = (map: Blob | Uint8Array, by = patch) => trouble(() => moru.apply(map, by, 'Ruins', () => {}));
	expect(applied(Buffer.from('Rar!'))).toBe('not-a-zip');
	expect(applied(zip([['notes.txt', Buffer.from('none')]]))).toBe('not-a-map');
	expect(applied(worlds.folder!.slice(0, 50_000))).toBe('damaged');
	expect(applied(worlds.folder!, Buffer.from('no patch'))).toBe('patch');
	const newer = JSON.parse(gunzipSync(patch).toString());
	expect(applied(worlds.folder!, gzipSync(JSON.stringify({ ...newer, version: newer.version + 1 })))).toBe('newer-patch');
	const gone = new (class extends Picked {
		override slice(): Picked { throw new DOMException('gone', 'NotReadableError'); }
	})(worlds.folder!);
	expect(applied(gone)).toBe('unreadable');
	expect(trouble(() => moru.fingerprint('a path' as unknown as Blob))).toBe('unreadable');
});
