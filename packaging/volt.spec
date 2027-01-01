%global debug_package %{nil}

Name:           volt
# x-release-please-start-version
Version:        1.3.2
# x-release-please-end
Release:        1%{?dist}
Summary:        Wayland on-screen display for media controls and keyboard locks
License:        MIT
URL:            https://github.com/washkinazy/volt
Source0:        https://github.com/washkinazy/volt/archive/refs/tags/v%{version}.tar.gz#/%{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.89
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk4-devel
BuildRequires:  gtk4-layer-shell-devel
Requires:       wireplumber
Requires:       brightnessctl
Requires:       /usr/bin/timeout
Suggests:       ddcutil

%description
Volt displays Wayland notifications for volume, brightness, and keyboard locks.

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
install -Dm644 config.example.toml %{buildroot}%{_datadir}/%{name}/config.example.toml
install -Dm644 themes/nord.toml %{buildroot}%{_datadir}/%{name}/themes/nord.toml

%files
%license LICENSE
%doc README.md CHANGELOG.md
%{_bindir}/%{name}
%dir %{_datadir}/%{name}
%{_datadir}/%{name}/config.example.toml
%dir %{_datadir}/%{name}/themes
%{_datadir}/%{name}/themes/nord.toml
