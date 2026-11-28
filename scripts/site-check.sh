#!/usr/bin/env bash
# Checks the static website in site/ before it ships. Exits 0 when all pass.
set -u
cd "$(dirname "$0")/.." || exit 1

fails=0
fail() { echo "FAIL: $*"; fails=$((fails + 1)); }

REPO="https://github.com/ajayuhjain89/grain"
API_REPO="https://api.github.com/repos/ajayuhjain89/grain"
API_LATEST="https://api.github.com/repos/ajayuhjain89/grain/releases/latest"
INDEX="site/index.html"
CSS="site/styles.css"

if [ ! -f "$INDEX" ]; then
  fail "$INDEX is missing"
  echo "site-check: $fails failure(s)"
  exit 1
fi

# 1. HTML parses. libxml2's parser predates HTML5 and inline SVG, so it calls
#    those tags "invalid"; every other parser error counts.
errors=$(xmllint --html --noout "$INDEX" 2>&1 | awk '
  /HTML parser error :/ { skip = ($0 ~ /Tag [A-Za-z0-9]+ invalid/); if (!skip) print; next }
  { if (!skip) print }')
if [ -n "$errors" ]; then
  fail "xmllint reports errors in $INDEX"
  echo "$errors"
fi

# 2. No em or en dashes anywhere (binary font files are skipped).
dashes=$(grep -rnI $'\xe2\x80\x94\|\xe2\x80\x93' site/ 2>/dev/null)
if [ -n "$dashes" ]; then
  fail "em or en dashes found"
  echo "$dashes"
fi

# 3. Every src=, href= and url( points at a local file, an in-page anchor,
#    the repo on GitHub, or mailto:.
check_ref() { # $1 = reference, $2 = file it appears in, $3 = base dir for relative paths
  local ref="$1" where="$2" base="$3" path
  case "$ref" in
    '#'*|mailto:*) return ;;
    "$REPO"|"$REPO"/*|"$REPO"#*) return ;;
    *://*|//*|data:*|javascript:*) fail "$where: disallowed reference $ref"; return ;;
  esac
  path="${ref%%[?#]*}"
  case "$path" in
    /*) path="site$path" ;;
    *) path="$base/$path" ;;
  esac
  case "$path" in */) path="${path}index.html" ;; esac
  [ -e "$path" ] || fail "$where: $ref points at a missing file"
}
while IFS= read -r ref; do check_ref "$ref" "$INDEX" site; done < <(
  grep -oE '(src|href)="[^"]*"' "$INDEX" | sed -E 's/^(src|href)="//; s/"$//')
for f in "$CSS" "$INDEX"; do
  [ -f "$f" ] || { fail "$f is missing"; continue; }
  while IFS= read -r ref; do check_ref "$ref" "$f" "$(dirname "$f")"; done < <(
    grep -oE 'url\([^)]*\)' "$f" | sed -E "s/^url\(['\"]?//; s/['\"]?\)$//")
done

# 3b. No other remote URLs in the page or stylesheet (the SVG namespace is not a request).
#     The Open Graph image is the one exception: link previews need an absolute URL, and until the
#     site has a domain it points at the file on GitHub. Only crawlers fetch it, never the page.
OG_IMAGE="https://raw.githubusercontent.com/ajayuhjain89/grain/main/site/img/og.jpg"
while IFS= read -r url; do
  case "$url" in
    http://www.w3.org/*) ;;
    "$OG_IMAGE") ;;
    "$REPO"|"$REPO"/*|"$REPO"#*) ;;
    *) fail "remote URL $url" ;;
  esac
done < <(cat "$INDEX" "$CSS" 2>/dev/null | grep -oE 'https?://[^"'"'"' )<>]+')

# 4. Scripts fetch only the two GitHub API URLs, and mention no other remote URL.
shopt -s nullglob
scripts=(site/*.js site/*.mjs)
for js in ${scripts[@]+"${scripts[@]}"}; do
  while IFS= read -r call; do
    arg=$(printf '%s' "$call" | sed -E 's/^fetch\([[:space:]]*//')
    case "$arg" in
      "\"$API_LATEST\""*|"'$API_LATEST'"*|"\"$API_REPO\""*|"'$API_REPO'"*) ;;
      *) fail "$js: fetch of something other than the GitHub API: $call" ;;
    esac
  done < <(grep -oE 'fetch\([^,)]*' "$js")
  while IFS= read -r url; do
    case "$url" in
      "$API_REPO"|"$API_LATEST"|"$REPO"|"$REPO"/*) ;;
      *) fail "$js: remote URL $url" ;;
    esac
  done < <(grep -oE 'https?://[^"'"'"'` )]+' "$js")
done

# 5. Size: site/ minus fonts and images stays under 300 KB, and each image
#    in site/img/ (screenshots, the Open Graph image) is under 300 KB itself.
bytes=$(find site -type f ! -path 'site/fonts/*' ! -path 'site/img/*' -print0 | xargs -0 cat | wc -c | tr -d ' ')
kb=$(( (bytes + 1023) / 1024 ))
if [ "$kb" -ge 300 ]; then
  fail "site/ is ${kb} KB without fonts and images (limit 300)"
fi
while IFS= read -r -d '' img; do
  ib=$(wc -c < "$img" | tr -d ' ')
  if [ "$ib" -ge 307200 ]; then
    fail "$img is $(( (ib + 1023) / 1024 )) KB (limit 300 per image)"
  fi
done < <(find site/img -type f -print0)

# 6. The figures and copy that must appear.
for s in "108 GB" "390 GB of 494 GB used" "an example Mac" "Get notified at launch" "1.8%"; do
  grep -qF "$s" "$INDEX" || fail "\"$s\" is missing from $INDEX"
done

if [ "$fails" -eq 0 ]; then
  echo "site-check: ok"
  exit 0
fi
echo "site-check: $fails failure(s)"
exit 1
