Name: omabot
Version: %{omabot_version}
Release: %{omabot_release}
Summary: Tu equipo de bots
License: Apache-2.0
BuildArch: x86_64
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

%description
Daemon, CLI y aplicación de escritorio de omaBOT.

%install
mkdir -p "%{buildroot}"
cp -a "%{_sourcedir}/payload/usr" "%{buildroot}/usr"

%files
/usr/bin/omabot
/usr/bin/omabotd
/usr/bin/omabot-desktop
/usr/lib/systemd/user/omabotd.service
/usr/share/applications/omabot.desktop
/usr/share/polkit-1/actions/es.omabot.policy
/usr/share/doc/omabot/LICENSE
/usr/share/doc/omabot/NOTICE
/usr/share/icons/hicolor/32x32/apps/omabot.png
/usr/share/icons/hicolor/64x64/apps/omabot.png
/usr/share/icons/hicolor/128x128/apps/omabot.png
/usr/share/icons/hicolor/256x256/apps/omabot.png
/usr/share/icons/hicolor/512x512/apps/omabot.png
/usr/share/icons/hicolor/scalable/apps/omabot.svg
