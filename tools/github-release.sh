#!/bin/bash
set -euo pipefail

usage() {
	echo "usage: github-release.sh status <tag> <manifest asset>" >&2
	echo "       github-release.sh publish <tag> <target commit> <title> <notes> <manifest file> <file>..." >&2
	exit 2
}

REPO=${GH_REPO:?GH_REPO must name the repository}

find_release() {
	gh api --paginate "repos/$REPO/releases?per_page=100" --jq ".[] | select(.tag_name == \"$1\")"
}

status() {
	local tag=$1 manifest=$2 json uploaded work
	json=$(find_release "$tag")
	if [ -z "$json" ]; then
		echo absent
		return
	fi
	if [ "$(jq -r .draft <<< "$json")" = true ]; then
		echo "deleting unfinished draft $tag" >&2
		gh api -X DELETE "repos/$REPO/releases/$(jq -r .id <<< "$json")" >/dev/null
		echo absent
		return
	fi
	uploaded=$(jq -r '.assets[] | select(.state == "uploaded") | .name' <<< "$json")
	grep -qxF "$manifest" <<< "$uploaded" || { echo "release $tag has no $manifest; fix it by hand" >&2; exit 1; }
	work=$(mktemp -d)
	gh release download "$tag" -R "$REPO" --pattern "$manifest" --dir "$work" >/dev/null
	while read -r _ name; do
		grep -qxF "$name" <<< "$uploaded" || { echo "release $tag lacks $name; fix it by hand" >&2; rm -rf "$work"; exit 1; }
	done < "$work/$manifest"
	rm -rf "$work"
	echo complete
}

publish() {
	local tag=$1 target=$2 title=$3 notes=$4 manifest=$5
	shift 5
	case "$(status "$tag" "$(basename "$manifest")")" in
	complete) echo "release $tag is complete"; return ;;
	absent) ;;
	esac
	gh release create "$tag" -R "$REPO" --prerelease --target "$target" --title "$title" --notes "$notes" "$manifest" "$@"
	[ "$(status "$tag" "$(basename "$manifest")")" = complete ] || { echo "release $tag is not complete after publishing" >&2; exit 1; }
	echo "published $tag"
}

[ $# -ge 1 ] || usage
command=$1
shift
case "$command" in
status) [ $# -eq 2 ] || usage; status "$@" ;;
publish) [ $# -ge 6 ] || usage; publish "$@" ;;
*) usage ;;
esac
