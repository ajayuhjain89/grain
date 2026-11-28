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
# The one link off GitHub: the Buy Me a Coffee page that pays for notarization, linked only from /support. A plain link, never fetched.
BMC="https://buymeacoffee.com/ayushjjainn"
CSS="site/styles.css"

if [ ! -f "$INDEX" ]; then
  fail "$INDEX is missing"
  echo "site-check: $fails failure(s)"
  exit 1
fi

# 1. HTML parses. libxml2's parser predates HTML5 and inline SVG, so it calls
#    those tags "invalid"; every other parser error counts.
PAGES=(site/*.html)
for page in "${PAGES[@]}"; do
  errors=$(xmllint --html --noout "$page" 2>&1 | awk '
    /HTML parser error :/ { skip = ($0 ~ /Tag [A-Za-z0-9]+ invalid/); if (!skip) print; next }
    { if (!skip) print }')
  if [ -n "$errors" ]; then
    fail "xmllint reports errors in $page"
    echo "$errors"
  fi
done

# 2. No em or en dashes anywhere (binary font files are skipped).
dashes=$(grep -rnI $'\xe2\x80\x94\|\xe2\x80\x93' site/ 2>/dev/null)
if [ -n "$dashes" ]; then
  fail "em or en dashes found"
  echo "$dashes"
fi

# 3. Every src=, href=, action= and url( points at a local file, an in-page anchor,
#    the repo on GitHub, or mailto:. A page can be linked without .html (/security), as Vercel serves it.
check_ref() { # $1 = reference, $2 = file it appears in, $3 = base dir for relative paths
  local ref="$1" where="$2" base="$3" path
  case "$ref" in
    '#'*|mailto:*) return ;;
    "$REPO"|"$REPO"/*|"$REPO"#*) return ;;
    "$BMC") return ;;
    *://*|//*|data:*|javascript:*) fail "$where: disallowed reference $ref"; return ;;
  esac
  path="${ref%%[?#]*}"
  case "$path" in
    /*) path="site$path" ;;
    *) path="$base/$path" ;;
  esac
  case "$path" in */) path="${path}index.html" ;; esac
  [ -e "$path" ] || [ -e "$path.html" ] || fail "$where: $ref points at a missing file"
}
for page in "${PAGES[@]}"; do
  while IFS= read -r ref; do check_ref "$ref" "$page" site; done < <(
    grep -oE '(src|href|action)="[^"]*"' "$page" | sed -E 's/^(src|href|action)="//; s/"$//')
done
for f in "$CSS" "$INDEX"; do
  [ -f "$f" ] || { fail "$f is missing"; continue; }
  while IFS= read -r ref; do check_ref "$ref" "$f" "$(dirname "$f")"; done < <(
    grep -oE 'url\([^)]*\)' "$f" | sed -E "s/^url\(['\"]?//; s/['\"]?\)$//")
done

# 3a. Buy Me a Coffee is linked from the Support page only; everywhere else links to /support.
for page in "${PAGES[@]}"; do
  [ "$page" = site/support.html ] && continue
  grep -qF "$BMC" "$page" && fail "$page links to Buy Me a Coffee directly (link to /support instead)"
done
grep -qF "href=\"$BMC\"" site/support.html 2>/dev/null || fail "site/support.html has no Buy Me a Coffee link"

# 3b. No other remote URLs in the page or stylesheet (the SVG namespace is not a request).
#     The site's own address is the one exception: og:url and the share image need absolute URLs.
#     Only crawlers fetch them, never the page.
SITE="https://grain-eight-jet.vercel.app"
while IFS= read -r url; do
  case "$url" in
    http://www.w3.org/*) ;;
    "$SITE"/|"$SITE"/img/og.jpg|"$SITE"/security|"$SITE"/how-it-works|"$SITE"/changelog|"$SITE"/contributing|"$SITE"/install|"$SITE"/feedback|"$SITE"/licence|"$SITE"/support|"$SITE"/404) ;;
    "$REPO"|"$REPO"/*|"$REPO"#*|"$REPO".git|"$BMC") ;;
    *) fail "remote URL $url" ;;
  esac
done < <(cat "${PAGES[@]}" "$CSS" 2>/dev/null | grep -oE 'https?://[^"'"'"' )<>]+')

# 4. Scripts fetch only the two GitHub API URLs and the site's own feedback function,
#    and mention no other remote URL.
shopt -s nullglob
scripts=(site/*.js site/*.mjs)
for js in ${scripts[@]+"${scripts[@]}"}; do
  while IFS= read -r call; do
    arg=$(printf '%s' "$call" | sed -E 's/^fetch\([[:space:]]*//')
    case "$arg" in
      "\"$API_LATEST\""*|"'$API_LATEST'"*|"\"$API_REPO\""*|"'$API_REPO'"*) ;;
      '"/api/feedback"'*) ;;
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

# 4b. The serverless functions in site/api/ talk to one place only: GitHub's API, to open an issue.
API_ISSUES="$API_REPO/issues"
api_js=(site/api/*.js)
[ -f site/api/feedback.js ] || fail "site/api/feedback.js is missing"
for js in ${api_js[@]+"${api_js[@]}"}; do
  while IFS= read -r url; do
    [ "$url" = "$API_ISSUES" ] || fail "$js: remote URL $url"
  done < <(grep -oE 'https?://[^"'"'"'` )]+' "$js")
  while IFS= read -r call; do
    [ "$call" = "fetch(ISSUES_URL" ] || fail "$js: fetch of something other than ISSUES_URL: $call"
  done < <(grep -oE 'fetch\([^,)]*' "$js")
  grep -q 'process.env.GITHUB_FEEDBACK_TOKEN' "$js" || fail "$js: the token must come from GITHUB_FEEDBACK_TOKEN"
done

# 5. Size: each page, with the stylesheet and every script it loads (and what those import),
#    stays under 300 KB, fonts and images aside. That's what a visitor downloads; the
#    serverless functions (api/) and tests (test/) never reach a browser. Each image in
#    site/img/ (screenshots, the Open Graph image) is under 300 KB itself.
page_deps() { # $1 = page; prints the local CSS and JS files it pulls in, following imports
  local queue seen f dep
  queue=$(grep -oE '(src|href)="/[^"]+\.(css|js|mjs)"' "$1" | sed -E 's/^(src|href)="\//site\//; s/"$//')
  seen=""
  while [ -n "$queue" ]; do
    f=$(printf '%s\n' "$queue" | head -1); queue=$(printf '%s\n' "$queue" | tail -n +2)
    case " $seen " in *" $f "*) continue ;; esac
    [ -f "$f" ] || continue
    seen="$seen $f"; echo "$f"
    case "$f" in *.js|*.mjs)
      for dep in $(grep -oE "(from|import\() *[\"'][./][^\"']+[\"']" "$f" | grep -oE "[\"'][^\"']+[\"']" | tr -d "\"'"); do
        queue=$(printf '%s\n%s' "$queue" "$(dirname "$f")/${dep#./}")
      done ;;
    esac
  done
}
for page in "${PAGES[@]}"; do
  bytes=$(cat "$page" $(page_deps "$page") | wc -c | tr -d ' ')
  kb=$(( (bytes + 1023) / 1024 ))
  [ "$kb" -lt 300 ] || fail "$page is ${kb} KB with its CSS and scripts (limit 300)"
done
while IFS= read -r -d '' img; do
  ib=$(wc -c < "$img" | tr -d ' ')
  if [ "$ib" -ge 307200 ]; then
    fail "$img is $(( (ib + 1023) / 1024 )) KB (limit 300 per image)"
  fi
done < <(find site/img -type f -print0)

# 6. The figures and copy that must appear.
for s in "108 GB" "390 GB of 494 GB used" "an example Mac" "Download Grain" "1.8%"; do
  grep -qF "$s" "$INDEX" || fail "\"$s\" is missing from $INDEX"
done

if [ "$fails" -eq 0 ]; then
  echo "site-check: ok"
  exit 0
fi
echo "site-check: $fails failure(s)"
exit 1
