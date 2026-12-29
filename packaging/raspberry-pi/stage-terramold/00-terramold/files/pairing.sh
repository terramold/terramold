#!/bin/bash
# Pairs this Pi with a Terramold account without a keyboard or a terminal.
#
# Runs `terramold pair` as the agent's user and shows its code on the
# screen (tty1) and on a page at http://<hostname>.local, which a phone on
# the same network can open. The page shows only the code: whoever types it
# on terramold.com gains this Pi in their account, which its owner sees.
set -euo pipefail

TERRAMOLD="${TERRAMOLD:-/usr/local/bin/terramold}"
TERRAMOLD_USER="${TERRAMOLD_USER:-terramold}"
PAGE_DIR="${PAGE_DIR:-/run/terramold-pairing}"
PORT="${PORT:-80}"
HOST="$(hostname)"

run_as_agent() {
	if [ "$(id -un)" = "$TERRAMOLD_USER" ]; then
		"$@"
	else
		runuser -u "$TERRAMOLD_USER" -- "$@"
	fi
}

escape() {
	sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/"/\&quot;/g'
}

write_page() {
	local code url qr
	code="$(printf '%s' "$1" | escape)"
	url="$(printf '%s' "$2" | escape)"
	qr=""
	if command -v qrencode >/dev/null 2>&1; then
		qr="$(qrencode -t SVG -o - "$2" | sed '1d')"
	fi
	mkdir -p "$PAGE_DIR"
	cat >"$PAGE_DIR/index.html.tmp" <<HTML
<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Pair $HOST with Terramold</title>
<style>body{font:18px/1.5 system-ui,sans-serif;max-width:28rem;margin:3rem auto;padding:0 1.5rem;color:#1f2328}
.code{font:600 2.4rem ui-monospace,monospace;letter-spacing:.1em;margin:1rem 0}
a{color:#f05a1a}svg{width:12rem;height:12rem}</style></head>
<body><h1>Pair $HOST with your Terramold account</h1>
<p>Open <a href="$url">terramold.com/ligar</a> on a phone where you are signed in, or scan the code, and type:</p>
<p class="code">$code</p>$qr
<p>This page goes away once the Pi is paired.</p></body></html>
HTML
	mv "$PAGE_DIR/index.html.tmp" "$PAGE_DIR/index.html"
}

serve_page() {
	python3 -m http.server --directory "$PAGE_DIR" --bind 0.0.0.0 "$PORT" >/dev/null 2>&1 &
	SERVER=$!
}

stop_page() {
	if [ -n "${SERVER:-}" ]; then
		kill "$SERVER" 2>/dev/null || true
	fi
	rm -rf "$PAGE_DIR"
}
trap stop_page EXIT

code="" url=""
serve_page
while IFS= read -r line; do
	printf '%s\n' "$line"
	case "$line" in
	*"type the code"*) code="$(printf '%s' "$line" | awk '{print $NF}')" ;;
	"(or open "*) url="${line#(or open }"; url="${url%)}" ;;
	esac
	if [ -n "$code" ] && [ -n "$url" ]; then
		write_page "$code" "$url"
		printf '\n  Pair this Pi: open %s and type %s\n  or open http://%s.local on your phone.\n\n' "$url" "$code" "$HOST"
		code="" url=""
	fi
done < <(run_as_agent "$TERRAMOLD" pair --name "$HOST" 2>&1)
wait $! 2>/dev/null
