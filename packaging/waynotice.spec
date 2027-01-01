%global debug_package %{nil}

Name:           waynotice
# x-release-please-start-version
Version:        0.3.5
# x-release-please-end
Release:        1%{?dist}
Summary:        Wayland notification daemon and on-screen display
License:        MIT
URL:            https://github.com/washkinazy/waynotice
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz#/%{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.89
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk4-devel
BuildRequires:  gtk4-layer-shell-devel
BuildRequires:  systemd-rpm-macros
Requires:       wireplumber
Requires:       brightnessctl
Requires:       /usr/bin/timeout
Suggests:       ddcutil

%description
Waynotice displays desktop notifications and system feedback for volume,
brightness, and keyboard locks.

%prep
%autosetup

%build
# Fetch development dependencies before the offline package tests.
cargo fetch --locked
cargo build --workspace --release --locked --offline

%check
cargo test --workspace --release --locked --offline
test "$(target/release/%{name} --version)" = "%{name} %{version}"

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}
install -Dm644 notifications.example.toml %{buildroot}%{_datadir}/%{name}/notifications.example.toml
install -d %{buildroot}%{_userunitdir}
sed 's|@WAYNOTICE@|%{_bindir}/%{name}|g' packaging/waynotice.service.in > %{buildroot}%{_userunitdir}/%{name}.service
install -Dm644 config.example.toml %{buildroot}%{_datadir}/%{name}/config.example.toml
install -Dm644 themes/nord.toml %{buildroot}%{_datadir}/%{name}/themes/nord.toml

%post
%systemd_user_post %{name}.service

%preun
%systemd_user_preun %{name}.service

%postun
%systemd_user_postun %{name}.service

%files
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/%{name}
%{_userunitdir}/%{name}.service
%dir %{_datadir}/%{name}
%{_datadir}/%{name}/config.example.toml
%{_datadir}/%{name}/notifications.example.toml
%dir %{_datadir}/%{name}/themes
%{_datadir}/%{name}/themes/nord.toml
