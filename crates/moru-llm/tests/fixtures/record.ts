// Regenerates the `expect` half of every fixture in this directory by running
// the scenario through oh-my-pi's own stream code with a fake `fetch`, so the
// Rust replay tests compare against what omp actually does with the same bytes.
//
//   OMP=path/to/oh-my-pi bun crates/moru-llm/tests/fixtures/record.ts
//
// OMP must be a checkout with `bun install` done and the pi-natives addon in
// `packages/natives/native/`. Only the scenarios below are rewritten; nothing
// here touches the network.

import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const omp = process.env.OMP;
if (!omp) throw new Error("set OMP to an oh-my-pi checkout");
// The checkout's location is only known at run time, so these cannot be static imports.
const { streamSimple } = await import(join(omp, "packages/ai/src/stream.ts"));
const { getBundledModel } = await import(join(omp, "packages/catalog/src/models.ts"));
const { buildModel } = await import(join(omp, "packages/catalog/src/build.ts"));

const here = import.meta.dir;

type Scenario = {
	name: string;
	provider: string;
	model: string;
	/** A model spec for providers without catalog rows (local servers). */
	spec?: Record<string, unknown>;
	env?: Record<string, string>;
	context: Record<string, unknown>;
	options: Record<string, unknown>;
	response: { status: number; headers?: Record<string, string>; body: string };
};

// Only stable, wire-relevant headers are recorded; omp adds its own user agent
// and SDK headers that moru does not copy.
const KEPT_HEADERS: Record<string, true> = {
	authorization: true,
	"x-api-key": true,
	"x-goog-api-key": true,
	"anthropic-version": true,
	"anthropic-beta": true,
	"chatgpt-account-id": true,
	originator: true,
	version: true,
	"session-id": true,
	session_id: true,
	"x-client-request-id": true,
	"content-type": true,
	accept: true,
};

function headerRecord(init: RequestInit | undefined): Record<string, string> {
	const out: Record<string, string> = {};
	const headers = new Headers(init?.headers ?? {});
	for (const [key, value] of headers) if (KEPT_HEADERS[key.toLowerCase()]) out[key.toLowerCase()] = value;
	return out;
}

// omp compresses large request bodies (gzip, or zstd for Codex); moru sends them plain.
const ZSTD_MAGIC = [0x28, 0xb5, 0x2f, 0xfd];
const GZIP_MAGIC = [0x1f, 0x8b];

function decodeBody(body: unknown): unknown {
	if (typeof body === "string") return JSON.parse(body);
	if (body instanceof Uint8Array) {
		const starts = (magic: number[]) => magic.every((byte, index) => body[index] === byte);
		const bytes = starts(ZSTD_MAGIC) ? Bun.zstdDecompressSync(body) : starts(GZIP_MAGIC) ? Bun.gunzipSync(body) : body;
		return JSON.parse(new TextDecoder().decode(bytes));
	}
	return null;
}

const GENERATED_ID = /^[A-Za-z0-9_.-]+_\d{10,}_\d+$/;

function cleanToolCall(call: Record<string, unknown>): Record<string, unknown> {
	const out: Record<string, unknown> = { id: call.id, name: call.name, arguments: call.arguments };
	if (typeof call.id === "string" && GENERATED_ID.test(call.id)) out.id = "<generated>";
	return out;
}

function cleanBlock(block: Record<string, unknown>): Record<string, unknown> {
	switch (block.type) {
		case "text":
			return { type: "text", text: block.text };
		case "thinking":
			return {
				type: "thinking",
				thinking: block.thinking,
				...(block.thinkingSignature ? { signature: block.thinkingSignature } : {}),
			};
		case "toolCall":
			return { type: "toolCall", ...cleanToolCall(block) };
		default:
			return { type: block.type };
	}
}

function cleanMessage(message: Record<string, unknown>): Record<string, unknown> {
	const usage = message.usage as Record<string, unknown>;
	return {
		stopReason: message.stopReason,
		content: (message.content as Record<string, unknown>[]).map(cleanBlock),
		usage: {
			input: usage.input,
			output: usage.output,
			cacheRead: usage.cacheRead,
			cacheWrite: usage.cacheWrite,
			totalTokens: usage.totalTokens,
			cost: usage.cost,
		},
		...(message.responseId ? { responseId: message.responseId } : {}),
		...(message.errorMessage ? { errorMessage: message.errorMessage } : {}),
		...(message.errorStatus ? { errorStatus: message.errorStatus } : {}),
	};
}

function cleanEvent(event: Record<string, unknown>): Record<string, unknown> {
	const out: Record<string, unknown> = { type: event.type };
	if (typeof event.contentIndex === "number") out.index = event.contentIndex;
	if (typeof event.delta === "string") out.delta = event.delta;
	if (typeof event.content === "string") out.content = event.content;
	if (event.toolCall) out.toolCall = cleanToolCall(event.toolCall as Record<string, unknown>);
	if (event.type === "done") {
		out.reason = event.reason;
		out.message = cleanMessage(event.message as Record<string, unknown>);
	}
	if (event.type === "error") {
		out.reason = event.reason;
		out.message = cleanMessage(event.error as Record<string, unknown>);
	}
	return out;
}

async function record(scenario: Scenario): Promise<Record<string, unknown>> {
	const saved: Record<string, string | undefined> = {};
	for (const [key, value] of Object.entries(scenario.env ?? {})) {
		saved[key] = process.env[key];
		process.env[key] = value;
	}
	try {
		const model = scenario.spec
			? buildModel(scenario.spec)
			: getBundledModel(scenario.provider, scenario.model);
		if (!model) throw new Error(`${scenario.name}: no catalog row ${scenario.provider}/${scenario.model}`);
		let request: Record<string, unknown> | undefined;
		const fetch = async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
			request = {
				method: init?.method ?? "GET",
				url: String(input instanceof Request ? input.url : input),
				headers: headerRecord(init),
				body: decodeBody(init?.body),
			};
			return new Response(scenario.response.body, {
				status: scenario.response.status,
				headers: scenario.response.headers ?? { "content-type": "text/event-stream" },
			});
		};
		const events: Record<string, unknown>[] = [];
		const stream = streamSimple(model, scenario.context, {
			...scenario.options,
			fetch,
			maxHttpAttempts: 1,
			maxRetryDelayMs: 0,
		});
		for await (const event of stream) events.push(cleanEvent(event as Record<string, unknown>));
		return { request, events };
	} finally {
		for (const [key, value] of Object.entries(saved)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
	}
}

for (const file of readdirSync(here).filter(name => name.endsWith(".json")).sort()) {
	const path = join(here, file);
	const fixture = JSON.parse(readFileSync(path, "utf8"));
	const scenario: Scenario = { name: file, ...fixture.scenario };
	fixture.expect = await record(scenario);
	writeFileSync(path, `${JSON.stringify(fixture, null, "\t")}\n`);
	console.log(`recorded ${file}: ${(fixture.expect.events as unknown[]).length} events`);
}
