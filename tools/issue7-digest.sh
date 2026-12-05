#!/bin/sh
set -eu

repo=${REPO:-bzumik1/wallview}
since=${1:-$(date -u -v-48H +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -d '48 hours ago' +%Y-%m-%dT%H:%M:%SZ)}
PATTERN=${2:-.}
export PATTERN

gh api --paginate "repos/$repo/issues/7/comments?since=$since&per_page=100" \
  --jq '.[] | select(.body | test(env.PATTERN; "i")) | "\(.id) \(.created_at[5:16]) " + ((.body | gsub("> \\[!NOTE\\]\\n> [^\\n]*\\n\\n"; "") | split("\n")[0])[0:200])'
