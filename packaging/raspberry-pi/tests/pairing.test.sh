#!/bin/bash
# Checks that pairing.sh shows the code from `terramold pair` on a local
# page while pairing runs, and takes the page down once pairing ends.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
script="$here/../stage-terramold/00-terramold/files/pairing.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat >"$work/terramold" <<'FAKE'
#!/bin/bash
# Stands in for `terramold pair`: prints what the real command prints, then
# waits until the test lets it finish.
echo "To pair $3, open https://terramold.com/ligar"
echo "and type the code  WDJB-MJHT"
echo "(or open https://terramold.com/ligar?code=WDJB-MJHT)"
echo "Waiting for you to confirm…"
while [ ! -e "$RELEASE" ]; do sleep 0.1; done
echo "Paired. This computer is now part of your Terramold account."
FAKE
chmod +x "$work/terramold"

port=$((20000 + RANDOM % 20000))
RELEASE="$work/release" TERRAMOLD="$work/terramold" TERRAMOLD_USER="$(id -un)" \
	PAGE_DIR="$work/page" PORT="$port" "$script" >"$work/screen" 2>&1 &
pid=$!

fail() {
	echo "FAIL: $1" >&2
	cat "$work/screen" >&2
	kill "$pid" 2>/dev/null || true
	exit 1
}

page=""
for _ in $(seq 50); do
	page="$(curl -fsS "http://127.0.0.1:$port/" 2>/dev/null || true)"
	case "$page" in *WDJB-MJHT*) break ;; esac
	sleep 0.1
done
case "$page" in *WDJB-MJHT*) ;; *) fail "the page does not show the code" ;; esac
case "$page" in *'href="https://terramold.com/ligar?code=WDJB-MJHT"'*) ;; *) fail "the page does not link to the pairing address" ;; esac
grep -q "type WDJB-MJHT" "$work/screen" || fail "the screen does not show the code"

touch "$work/release"
wait "$pid" || fail "pairing.sh did not end cleanly after pairing"
grep -q "Paired." "$work/screen" || fail "the screen does not say it paired"
[ ! -e "$work/page" ] || fail "the page is still there after pairing"
if curl -fsS "http://127.0.0.1:$port/" >/dev/null 2>&1; then
	fail "the page is still served after pairing"
fi
echo "ok: pairing page shows the code and goes away"
