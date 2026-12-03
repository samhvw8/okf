/**
 * okf-docs — pi adapter for the okf hooks (https://github.com/samhvw8/okf).
 *
 * Runs the okf binary, so the text and the bundle search have one source of truth:
 *   - session start: `okf hook session-start` (bundle pointer + root index), built once
 *     per session and cwd and appended to the system prompt, so it stays byte-stable
 *     for prompt caching.
 *   - each user prompt: `okf hook prompt` (matching sections and decisions, or nothing),
 *     added as a hidden custom message, so the system prompt never changes per turn.
 * The stop check (`okf hook stop`) is not wired here: it reads a Claude Code transcript.
 * Install with `okf install`, or copy this file to ~/.pi/agent/extensions/okf-docs.ts.
 * Silent on any failure: a missing okf or a timeout never blocks a turn.
 */
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const SESSION_START = "session-start";
const PROMPT = "prompt";

function run(hook: string, input: Record<string, unknown>): string | undefined {
	const r = spawnSync("okf", ["hook", hook], { input: JSON.stringify(input), encoding: "utf8", timeout: 5_000 });
	if (r.status !== 0) return undefined;
	const out = (r.stdout ?? "").trim();
	return out || undefined;
}

export default function okfDocs(pi: ExtensionAPI) {
	let session = `pi-${randomUUID()}`;
	let note: string | null | undefined;
	let noteCwd: string | undefined;

	pi.on("session_start", () => {
		session = `pi-${randomUUID()}`;
		note = undefined;
	});

	pi.on("before_agent_start", async (event, ctx) => {
		if (note === undefined || noteCwd !== ctx.cwd) {
			note = run(SESSION_START, { session_id: session, cwd: ctx.cwd, source: "startup", harness: "pi" }) ?? null;
			noteCwd = ctx.cwd;
		}
		const prompt = (event as { prompt?: string }).prompt ?? "";
		const hint = prompt.trim() ? run(PROMPT, { session_id: session, cwd: ctx.cwd, prompt, harness: "pi" }) : undefined;
		if (!note && !hint) return;
		return {
			...(note ? { systemPrompt: `${event.systemPrompt}\n\n${note}` } : {}),
			...(hint ? { message: { customType: "okf-context", content: hint, display: false } } : {}),
		};
	});
}
