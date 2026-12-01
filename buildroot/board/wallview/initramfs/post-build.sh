#!/bin/bash
set -euo pipefail

TARGET=$1
READELF=$(ls "$HOST_DIR"/bin/*-readelf | head -n 1)

for library in libstdc++ libgfortran libgomp; do
	rm -f "$TARGET"/lib/"$library".so* "$TARGET"/usr/lib/"$library".so*
done

missing=""
while read -r file; do
	while read -r library; do
		[ -e "$TARGET/lib/$library" ] || [ -e "$TARGET/usr/lib/$library" ] || missing="$missing $file:$library"
	done < <("$READELF" -d "$file" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' || true)
done < <(find "$TARGET" -type f)
if [ -n "$missing" ]; then
	echo "shared libraries missing in the initramfs:$missing" >&2
	exit 1
fi
