#!/bin/bash
# 把装好的目录打成 .deb、.rpm：tools/linux-packages.sh <目录> <标签> <平台，如 linux-x64> <出到哪，不带后缀>。装在 /opt/edith-desktop，
# 应用菜单里有，命令是 edith-desktop。更新由程序自己下新的包、请系统问密码（src/update.rs）。
set -euo pipefail
FROM="$1"; VERSION="${2#v}"; KEY="$3"; OUT="$4"
RPM= # Fedora、openSUSE 早就没有 32 位的了，不打
case "$KEY" in
  linux-x64) ARCH=amd64 RPM=x86_64 ;; linux-arm64) ARCH=arm64 RPM=aarch64 ;; linux-x86) ARCH=i386 ;;
  linux-armv7) ARCH=armhf ;; linux-riscv64) ARCH=riscv64 RPM=riscv64 ;; linux-loong64) ARCH=loong64 RPM=loongarch64 ;;
  *) echo "不会打 $KEY 的包" >&2; exit 1 ;;
esac
# 没有打包的工具：自己编着玩就算了，发布时不行
has() { command -v "$1" > /dev/null || { echo "没有 $1，不打这种包" >&2; [ -z "${CI:-}" ] || exit 1; return 1; }; }
LIBC=2.28; [ "$KEY" != linux-loong64 ] || LIBC=2.36
W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT; D="$W/all"
mkdir -p "$D/opt/edith-desktop" "$D/usr/bin" "$D/usr/share/applications" "$D/usr/share/icons/hicolor/256x256/apps" "$D/usr/share/doc/edith-desktop"
install -m 755 "$FROM/edith-desktop" "$FROM/edith" "$D/opt/edith-desktop/"
install -m 644 "$FROM/edith.version" "$D/opt/edith-desktop/"
install -m 644 "$FROM/icon.png" "$D/usr/share/icons/hicolor/256x256/apps/edith-desktop.png"
ln -s /opt/edith-desktop/edith-desktop "$D/usr/bin/edith-desktop"
cat > "$D/usr/share/applications/edith-desktop.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=EDITH
Exec=/opt/edith-desktop/edith-desktop
Icon=edith-desktop
Categories=Development;
StartupWMClass=edith-desktop
DESKTOP
printf 'EDITH 桌面端 https://github.com/integemjack/edith.build\nMIT 或 Apache-2.0，随你选。\n' > "$D/usr/share/doc/edith-desktop/copyright"
chmod 644 "$D/usr/share/applications/edith-desktop.desktop" "$D/usr/share/doc/edith-desktop/copyright"

# 系统库是跑起来才找的（X11、Wayland 有哪个用哪个），程序里看不出来，照着写。.rpm 写库的文件名：各家的包名不一样
if [ -n "$RPM" ] && has rpmbuild; then
  {
    cat <<SPEC
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
%global _binary_payload w7.xzdio
Name: edith-desktop
Version: $VERSION
Release: 1
Summary: EDITH desktop client
License: MIT OR Apache-2.0
URL: https://github.com/integemjack/edith.build
AutoReqProv: no
Requires: libc.so.6(GLIBC_$LIBC)(64bit), curl, xdg-utils
Recommends: mesa-vulkan-drivers, google-noto-sans-cjk-fonts, polkit, xdg-desktop-portal, openssh-clients, pulseaudio-utils
Suggests: ffmpeg-free
SPEC
    for so in X11.so.6 X11-xcb.so.1 xcb.so.1 Xcursor.so.1 Xi.so.6 xkbcommon.so.0 xkbcommon-x11.so.0 wayland-client.so.0 wayland-egl.so.1 EGL.so.1 vulkan.so.1; do echo "Requires: lib$so()(64bit)"; done
    printf '%s\n' '%description' 'The desktop app for the EDITH agent. Comes with EDITH itself.' '%install' "cp -a '$D/.' %{buildroot}/" '%files' '%defattr(-,root,root)' /opt/edith-desktop
    (cd "$D" && find usr ! -type d | sed 's#^#/#')
  } > "$W/edith-desktop.spec"
  rpmbuild -bb --quiet --target "$RPM-linux" --define "_topdir $W/rpm" --define "_rpmfilename out.rpm" "$W/edith-desktop.spec"
  mv -f "$W/rpm/RPMS/out.rpm" "$OUT.rpm"
fi
has dpkg-deb || exit 0
mkdir "$D/DEBIAN"
cat > "$D/DEBIAN/control" <<CONTROL
Package: edith-desktop
Version: $VERSION
Architecture: $ARCH
Maintainer: integemjack <integemjack@users.noreply.github.com>
Installed-Size: $(du -sk "$D/opt" | cut -f1)
Depends: libc6 (>= $LIBC), libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-egl1, libegl1, libvulkan1, curl, xdg-utils
Recommends: mesa-vulkan-drivers, fonts-noto-cjk | fonts-wqy-microhei | fonts-droid-fallback, pkexec | policykit-1, xdg-desktop-portal, openssh-client, pulseaudio-utils
Suggests: ffmpeg
Section: devel
Priority: optional
Homepage: https://github.com/integemjack/edith.build
Description: EDITH desktop client
 The desktop app for the EDITH agent. Comes with EDITH itself.
CONTROL
rm -f "$OUT.deb"
dpkg-deb --root-owner-group -Zxz --build "$D" "$OUT.deb" # 老一点的 dpkg 不认 zstd
