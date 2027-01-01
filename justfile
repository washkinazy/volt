set positional-arguments

build_dir := if env("GITHUB_ACTIONS", "") == "true" { "target" } else { "target/podman/build" }

build: (_cargo "build" "--release" "--locked")

install: build
    #!/usr/bin/env bash
    set -euo pipefail
    case "${XDG_DATA_HOME:-}" in
        /*) data_dir="$XDG_DATA_HOME/waynotice" ;;
        *) data_dir="$HOME/.local/share/waynotice" ;;
    esac
    systemd_dir="${data_dir%/waynotice}/systemd"
    unit_dir="$systemd_dir/user"
    examples_dir="$data_dir/examples"
    if [[ -L "$data_dir" || -L "$examples_dir" || -L "$examples_dir/themes" ]]; then
        echo "Waynotice's example directories must not be symbolic links." >&2
        exit 1
    fi
    if [[ -L "$systemd_dir" || -L "$unit_dir" ]]; then
        echo "Waynotice's systemd data directories must not be symbolic links." >&2
        exit 1
    fi
    install -DTm644 -- config.example.toml "$examples_dir/config.example.toml"
    install -DTm644 -- notifications.example.toml "$examples_dir/notifications.example.toml"
    sed 's|@WAYNOTICE@|%h/.local/bin/waynotice|g' packaging/waynotice.service.in |
        install -DTm644 -- /dev/stdin "$unit_dir/waynotice.service"
    install -DTm644 -- themes/nord.toml "$examples_dir/themes/nord.toml"
    install -DTm755 -- "{{build_dir}}/release/waynotice" "$HOME/.local/bin/waynotice"

uninstall:
    #!/usr/bin/env bash
    set -euo pipefail
    case "${XDG_DATA_HOME:-}" in
        /*) data_dir="$XDG_DATA_HOME/waynotice" ;;
        *) data_dir="$HOME/.local/share/waynotice" ;;
    esac

    remove_installed_file() {
        if [[ ! -d "$1" || -L "$1" ]]; then
            rm -f -- "$1"
        fi
    }

    remove_empty_dir() {
        if [[ -d "$1" && ! -L "$1" ]]; then
            rmdir --ignore-fail-on-non-empty -- "$1"
        fi
    }

    remove_installed_file "$HOME/.local/bin/waynotice"
    systemd_dir="${data_dir%/waynotice}/systemd"
    if [[ ! -L "$systemd_dir" && ! -L "$systemd_dir/user" ]]; then
        remove_installed_file "$systemd_dir/user/waynotice.service"
    fi
    examples_dir="$data_dir/examples"
    if [[ ! -L "$data_dir" && ! -L "$examples_dir" ]]; then
        remove_installed_file "$examples_dir/config.example.toml"
        remove_installed_file "$examples_dir/notifications.example.toml"
        if [[ ! -L "$examples_dir/themes" ]]; then
            remove_installed_file "$examples_dir/themes/nord.toml"
            remove_empty_dir "$examples_dir/themes"
        fi
        remove_empty_dir "$examples_dir"
        remove_empty_dir "$data_dir"
    fi

check: (_cargo "check" "--all-targets" "--locked")

test: (_cargo "test" "--locked")

run *args="daemon": (_cargo "build" "--locked")
    "./{{build_dir}}/debug/waynotice" "$@"

[private]
_cargo *args:
    #!/usr/bin/env bash
    set -euo pipefail
    # GitHub Actions already runs the install check in a Fedora build container.
    if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
        CARGO_TARGET_DIR="$PWD/{{build_dir}}" exec cargo "$@"
    fi
    cache_dir="$PWD/target/podman"
    mkdir -p "$cache_dir/cargo" "$cache_dir/build"
    image=$(podman build --layers --quiet --tag localhost/waynotice-dev:fedora45 .)
    exec podman run --rm --userns=keep-id \
        --volume "$PWD:/workspace:ro,z" \
        --volume "$cache_dir/cargo:/cargo:rw,z" \
        --volume "$cache_dir/build:/build:rw,z" \
        --workdir /workspace \
        --env CARGO_HOME=/cargo \
        --env CARGO_TARGET_DIR=/build \
        "$image" cargo "$@"
