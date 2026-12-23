#!/bin/sh
# Plays Claude Code from what version 2.1.353 printed in each case. The text in
# [[brackets]] of a prompt picks the case.
here=${0%/*}
say() { printf '%s\n' "$1"; }

case "$*" in
--version)
	cat "$here/version"
	exit
	;;
"auth login")
	echo "Opening browser to sign in…"
	echo "$$" >"$here/browser"
	if [ -f "$here/login-fails" ]; then
		cat "$here/login-fails" >&2
		exit 1
	fi
	while [ ! -f "$here/came-back" ]; do sleep 0.02; done
	cp "$here/came-back" "$here/status.json"
	echo "Login successful."
	exit
	;;
*"auth status --json")
	echo asked >>"$here/asked"
	cat "$here/status.json"
	grep -q '"loggedIn": true' "$here/status.json"
	exit
	;;
*"auth status --text")
	cat "$here/status.txt"
	exit
	;;
esac

run="$here/runs/$$"
mkdir -p "$run"
env >"$run/env"
pwd >"$run/cwd"
printf '%s\n' "$@" >"$run/args"
while [ $# -gt 0 ]; do
	[ "$1" = --system-prompt-file ] && cp "$2" "$run/system" && say "$2" >"$run/system-path"
	shift
done
cat >"$run/prompt"
case=$(sed -n 's/.*\[\[\([a-z-]*\)\]\].*/\1/p' "$run/prompt" | head -n 1)

event() { say '{"type":"stream_event","event":'"$1"',"parent_tool_use_id":null}'; }
start() {
	event '{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-haiku-5-5","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":120,"cache_creation_input_tokens":1000,"cache_read_input_tokens":2000,"cache_creation":{"ephemeral_5m_input_tokens":1000,"ephemeral_1h_input_tokens":0},"output_tokens":1,"service_tier":"standard"}}}'
}
words() {
	event '{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}'
	event '{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"'"$1"'"}}'
}
stop() {
	ended=$1
	say '{"type":"assistant","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-haiku-5-5","content":[],"stop_reason":null},"parent_tool_use_id":null}'
	event '{"type":"content_block_stop","index":0}'
	event '{"type":"message_delta","delta":{"stop_reason":"'"$1"'","stop_sequence":null},"usage":{"output_tokens":40}}'
	event '{"type":"message_stop"}'
}
compass='{\"1\": \"나침반\"}'
usage='"modelUsage":{"claude-haiku-5-5":{"inputTokens":120,"outputTokens":40,"cacheReadInputTokens":2000,"cacheCreationInputTokens":1000,"webSearchRequests":0,"costUSD":0.000177,"contextWindow":1000000,"maxOutputTokens":128000}}'
# The first answer reaches the budget moru sets, and that ends the run.
good() {
	say '{"type":"result","subtype":"error_max_budget_usd","is_error":true,"errors":["Reached maximum budget ($0.000001)"],"stop_reason":"'"${ended:-end_turn}"'","terminal_reason":"budget_exhausted","num_turns":1,"total_cost_usd":0.000177,'"$usage"'}'
	exit 1
}
# How it ends where Claude Code does not know the model's price.
unpriced() {
	say '{"type":"result","subtype":"success","is_error":false,"api_error_status":null,"result":"'"$compass"'","stop_reason":"end_turn","terminal_reason":"completed","num_turns":1,"total_cost_usd":0,"modelUsage":{"claude-haiku-9":{"inputTokens":7,"outputTokens":3,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0}}}'
	exit
}
allowed() { say '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","isUsingOverage":false}}'; }
# What stands in for an answer: the error, its HTTP status or null, a word of its own or null, and the text.
fault() {
	say '{"type":"assistant","message":{"content":[{"type":"text","text":"'"$4"'"}],"stop_reason":"stop_sequence","model":"<synthetic>"},"error":"'"$1"'","is_api_error_message":true,"api_error_status":'"$2"',"api_error":'"$3"'}'
	say '{"type":"result","subtype":"success","is_error":true,"api_error_status":'"$2"',"api_error":'"$3"',"result":"'"$4"'","stop_reason":"stop_sequence","terminal_reason":"api_error","num_turns":1,"total_cost_usd":0,"modelUsage":{}}'
	exit 1
}
in_90_minutes=$(($(date +%s) + 5400))

case $case in
dies)
	echo "Killed by something" >&2
	exit 3
	;;
flags)
	echo "error: unknown option '--include-partial-messages'" >&2
	exit 1
	;;
startup)
	say '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"stop_reason":null,"total_cost_usd":0,"errors":["Configuration error in .claude.json: JSON Parse error"],"startup_failure_reason":"config_error"}'
	exit 1
	;;
esac
say '{"type":"system","subtype":"init","tools":[],"mcp_servers":[],"model":"claude-haiku-5-5","apiKeySource":"none","claude_code_version":"2.1.353"}'
say '{"type":"system","subtype":"status","status":"requesting"}'
case $case in
broken-off)
	start
	words '{\"1\": \"나'
	say '{"type":"system","subtype":"api_retry","attempt":1,"max_retries":2,"retry_delay_ms":1,"error_status":null,"error":"unknown"}'
	start
	words "$compass"
	stop end_turn
	good
	;;
without-events)
	say '{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"'"$compass"'"}]}}'
	good
	;;
unpriced)
	start
	words "$compass"
	stop end_turn
	unpriced
	;;
cut)
	start
	words '{\"1\": \"half of an ans'
	stop max_tokens
	good
	;;
refusal)
	start
	stop refusal
	good
	;;
goes-on)
	start
	words '{\"1\": \"half of an ans'
	stop max_tokens
	say '{"type":"user","message":{"content":[{"type":"text","text":"Output token limit hit. Resume directly"}]},"isSynthetic":true}'
	sleep 0.5
	echo again >"$here/went-on"
	;;
names)
	start
	words '{\"1\": \"Person@Example.com\"}'
	stop end_turn
	good
	;;
overloaded) fault server_error 529 null "API Error: 529 Overloaded. This is a server-side issue, usually temporary" ;;
server-error) fault server_error 500 null "API Error: 500 Internal server error." ;;
throttled)
	say '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","isUsingOverage":false}}'
	fault rate_limit 429 null "API Error: Server is temporarily limiting requests (not your usage limit)"
	;;
window)
	say '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":'"$in_90_minutes"',"rateLimitType":"five_hour","overageStatus":"rejected","overageDisabledReason":"org_level_disabled","isUsingOverage":false}}'
	fault rate_limit 429 '"usage_limit_reached"' "You've hit your 5-hour limit · resets 10:28pm (Asia/Seoul)"
	;;
credit) fault billing_error 400 null "Credit balance is too low" ;;
signed-out) fault authentication_failed null '"no_credential"' "Not logged in · Please run /login" ;;
forbidden) fault authentication_failed 403 '"request_forbidden"' "API Error: 403 Your account does not have access to this." ;;
no-model) fault model_not_found 404 null "There's an issue with the selected model (claude-haiku-5-5). It may not exist or you may not have access to it." ;;
too-old) fault unknown 400 null "API Error: 400 Claude Code 2.1.353 does not support this model; version 2.1.999 or newer is required. Run \`claude update\`." ;;
too-long) fault invalid_request 400 '"prompt_too_long"' "Prompt is too long" ;;
offline) fault server_error null '"connection_failed"' "API Error: Can't reach the API server — check your internet or DNS (EAI_AGAIN)" ;;
overage)
	start
	words "$compass"
	stop end_turn
	say '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":'"$in_90_minutes"',"rateLimitType":"five_hour","overageStatus":"allowed","isUsingOverage":true}}'
	good
	;;
hang)
	sleep 300 &
	echo "$$ $!" >"$here/hanging"
	wait
	;;
stubborn)
	trap '' TERM
	echo "$$" >"$here/hanging"
	while :; do sleep 0.05; done
	;;
crowd)
	mkdir -p "$here/crowd/$$"
	ls "$here/crowd" | wc -l >>"$here/peaks"
	sleep 0.4
	rmdir "$here/crowd/$$"
	start
	words "$compass"
	stop end_turn
	good
	;;
*)
	start
	words "$compass"
	stop end_turn
	allowed
	good
	;;
esac
