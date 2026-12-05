#!/bin/sh
set -e

TARGET=$1
WALLVIEW=$(cd "$BR2_EXTERNAL_WALLVIEW_PATH/.." && pwd)
LOCAL=$WALLVIEW/local

mkdir -p "$TARGET/data" "$TARGET/userdata" "$TARGET/usr/lib/wallview/chromium" "$TARGET/lib/firmware"
rm -f "$TARGET/etc/init.d/S95wallview-health"

rm -rf "$TARGET/usr/share/clc"
rm -f "$TARGET"/usr/lib/libclang*.so* "$TARGET"/usr/lib/libLLVMSPIRVLib.so* \
	"$TARGET"/usr/lib/libLTO.so* "$TARGET"/usr/lib/libRemarks.so* \
	"$TARGET"/usr/bin/amdgpu-arch "$TARGET"/usr/bin/nvptx-arch "$TARGET"/usr/bin/offload-arch \
	"$TARGET"/usr/bin/diagtool "$TARGET"/usr/bin/llvm-spirv "$TARGET"/usr/bin/spirv-*
install -D -m 0755 "$WALLVIEW/initramfs/wallview-boot" "$TARGET/usr/sbin/wallview-boot"
sh "$BR2_EXTERNAL_WALLVIEW_PATH/board/wallview/inittab-arm.sh" "$TARGET/etc/inittab"

grep -qx '::shutdown:/etc/init.d/rcK' "$TARGET/etc/inittab"
grep -qx '::shutdown:/usr/sbin/wallview-log shutdown-begin' "$TARGET/etc/inittab" ||
	sed -i 's|^::shutdown:/etc/init.d/rcK$|::shutdown:/usr/sbin/wallview-log shutdown-begin\n&|' "$TARGET/etc/inittab"
grep -qx '::shutdown:/usr/sbin/wallview-log shutdown-begin' "$TARGET/etc/inittab"

if [ -f "$LOCAL/wifi/ssid" ] && [ -f "$LOCAL/wifi/psk" ]; then
	ssid=$(tr -d '\r\n' < "$LOCAL/wifi/ssid")
	{
		echo "ctrl_interface=/run/wpa_supplicant"
		tr -d '\r\n' < "$LOCAL/wifi/psk" | wpa_passphrase "$ssid" | grep -v '^[[:space:]]*#psk='
	} > "$TARGET/etc/wpa_supplicant.conf"
	chmod 0600 "$TARGET/etc/wpa_supplicant.conf"
else
	rm -f "$TARGET/etc/wpa_supplicant.conf"
fi

rm -rf "$TARGET/root/.ssh"
if [ -f "$LOCAL/ssh/authorized_keys" ]; then
	install -d -m 0700 "$TARGET/root/.ssh"
	install -m 0600 "$LOCAL/ssh/authorized_keys" "$TARGET/root/.ssh/authorized_keys"
else
	ln -s /data/wallview/ssh "$TARGET/root/.ssh"
fi

CROSS=$(sed -n 's/^BR2_TOOLCHAIN_EXTERNAL_PREFIX="\(.*\)"$/\1/p' "$BR2_CONFIG")
if "$HOST_DIR/bin/pkg-config" --exists wpe-platform-2.0; then
	"$HOST_DIR/bin/$CROSS-gcc" -O2 -s -Wall -Wextra -Werror \
		-o "$TARGET/usr/bin/wallview-browser" \
		"$BR2_EXTERNAL_WALLVIEW_PATH/board/wallview/browser/wallview-browser.c" \
		$("$HOST_DIR/bin/pkg-config" --cflags --libs wpe-webkit-2.0 wpe-platform-2.0 gio-unix-2.0)
else
	echo "post-build: WebKit has no WPE platform API, wallview-browser not built" >&2
	rm -f "$TARGET/usr/bin/wallview-browser"
fi

"$HOST_DIR/bin/$CROSS-gcc" -O2 -s -Wall -Wextra -Werror \
	-o "$TARGET/usr/bin/wallview-touch" \
	"$BR2_EXTERNAL_WALLVIEW_PATH/board/wallview/touch/wallview-touch.c"

"$HOST_DIR/bin/$CROSS-gcc" -O2 -s -shared -fPIC -Wall -Wextra -Werror \
	-o "$TARGET/usr/lib/wallview/kiosk-preload.so" \
	"$BR2_EXTERNAL_WALLVIEW_PATH/board/wallview/kiosk/wallview-kiosk-preload.c"
chmod 0644 "$TARGET/usr/lib/wallview/kiosk-preload.so"

"$HOST_DIR/bin/$CROSS-gcc" -O2 -s -static -Wall -Wextra -Werror \
	-o "$TARGET/usr/sbin/wallview-state" \
	"$WALLVIEW/initramfs/state/wallview-state.c"

CARGO=$HOME/.cargo/bin/cargo
env -i HOME="$HOME" PATH=/usr/bin:/bin CARGO_TARGET_DIR="$HOME/build/agent-target" \
	"$CARGO" build --release --locked --manifest-path "$WALLVIEW/agent/Cargo.toml"
install -D -m 0755 "$HOME/build/agent-target/release/wallview-agent" "$TARGET/usr/bin/wallview-agent"
install -D -m 0755 "$HOME/build/agent-target/release/wallview-kiosk" "$TARGET/usr/bin/wallview-kiosk"

env -i HOME="$HOME" PATH=/usr/bin:/bin CARGO_TARGET_DIR="$HOME/build/ui-target" \
	"$CARGO" build --release --locked --manifest-path "$WALLVIEW/ui/Cargo.toml"
install -D -m 0755 "$HOME/build/ui-target/release/wallview-ui" "$TARGET/usr/bin/wallview-ui"

FONT_VENV=$HOME/build/fonts-venv-fonttools-4.62.1-brotli-1.1.0
if ! env -i "$FONT_VENV/bin/python" -c 'import brotli, sys; from importlib.metadata import version; sys.exit((version("fonttools"), version("brotli")) != ("4.62.1", "1.1.0"))' 2>/dev/null; then
	rm -rf "$FONT_VENV"
	env -i HOME="$HOME" PATH=/usr/bin:/bin /usr/bin/python3 -m venv "$FONT_VENV"
	env -i HOME="$HOME" PATH=/usr/bin:/bin "$FONT_VENV/bin/pip" install -q fonttools==4.62.1 brotli==1.1.0
fi
rm -rf "$TARGET/usr/share/wallview/ui"
env -i HOME="$HOME" PATH=/usr/bin:/bin SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}" "$FONT_VENV/bin/python" \
	"$WALLVIEW/tools/fonts/inter-static.py" \
	"$TARGET/usr/share/wallview/fonts/InterVariable.woff2" "$TARGET/usr/share/wallview/ui/fonts"
chmod 0755 "$TARGET/usr/share/wallview/ui" "$TARGET/usr/share/wallview/ui/fonts"
chmod 0644 "$TARGET"/usr/share/wallview/ui/fonts/*.ttf

version=${WALLVIEW_VERSION:-$(cat "$WALLVIEW/VERSION").dev0}
variant=${WALLVIEW_VARIANT:-dev}
printf '%s\n' "$version" | grep -Eqx '[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)(b[1-9][0-9]*|\.dev(0|[1-9][0-9]*))?' ||
	{ echo "invalid WallView version '$version'" >&2; exit 1; }
rm -f "$TARGET/usr/lib/os-release"
cat > "$TARGET/usr/lib/os-release" <<OS_RELEASE
NAME="WallView OS"
ID=wallview
ID_LIKE=buildroot
VERSION="$version"
VERSION_ID=$version
PRETTY_NAME="WallView OS $version"
WALLVIEW_VARIANT=$variant
OS_RELEASE
ln -sfn ../usr/lib/os-release "$TARGET/etc/os-release"

KEYS=$BR2_EXTERNAL_WALLVIEW_PATH/board/wallview/keys
install -d -m 0755 "$TARGET/etc/rauc"
case "$variant" in
dev) cat "$KEYS/release-root.crt" "$KEYS/dev-root.crt" > "$TARGET/etc/rauc/keyring.pem" ;;
release) cat "$KEYS/release-root.crt" > "$TARGET/etc/rauc/keyring.pem" ;;
*) echo "WALLVIEW_VARIANT must be dev or release, not '$variant'" >&2; exit 1 ;;
esac
chmod 0644 "$TARGET/etc/rauc/keyring.pem"
if [ "$variant" = release ] && grep -qxF "$(sed -n 2p "$KEYS/dev-root.crt")" "$TARGET/etc/rauc/keyring.pem"; then
	echo "the release keyring contains the development root" >&2
	exit 1
fi
