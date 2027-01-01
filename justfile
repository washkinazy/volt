set positional-arguments

build_dir := if env("GITHUB_ACTIONS", "") == "true" { "target" } else { "target/podman/build" }

build: (_cargo "build" "--release" "--locked")

install: build
    #!/usr/bin/env bash
    set -euo pipefail
    case "${XDG_DATA_HOME:-}" in
        /*) data_dir="$XDG_DATA_HOME/volt" ;;
        *) data_dir="$HOME/.local/share/volt" ;;
    esac
    examples_dir="$data_dir/examples"
    if [[ -L "$data_dir" || -L "$examples_dir" || -L "$examples_dir/themes" ]]; then
        echo "Volt's example directories must not be symbolic links." >&2
        exit 1
    fi
    install -DTm644 -- config.example.toml "$examples_dir/config.example.toml"
    install -DTm644 -- themes/nord.toml "$examples_dir/themes/nord.toml"
    install -DTm755 -- "{{build_dir}}/release/volt" "$HOME/.local/bin/volt"

uninstall:
    #!/usr/bin/env bash
    set -euo pipefail
    case "${XDG_DATA_HOME:-}" in
        /*) data_dir="$XDG_DATA_HOME/volt" ;;
        *) data_dir="$HOME/.local/share/volt" ;;
    esac
    case "${XDG_CONFIG_HOME:-}" in
        /*) config_dir="$XDG_CONFIG_HOME/volt" ;;
        *) config_dir="$HOME/.config/volt" ;;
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

    remove_installed_file "$HOME/.local/bin/volt"
    examples_dir="$data_dir/examples"
    if [[ ! -L "$data_dir" && ! -L "$examples_dir" ]]; then
        remove_installed_file "$examples_dir/config.example.toml"
        if [[ ! -L "$examples_dir/themes" ]]; then
            remove_installed_file "$examples_dir/themes/nord.toml"
            remove_empty_dir "$examples_dir/themes"
        fi
        remove_empty_dir "$examples_dir"
        remove_empty_dir "$data_dir"
    fi

    # Older installers wrote examples into the live configuration directory.
    # Keep edited settings, along with the Nord theme they might reference.
    if [[ ! -L "$config_dir" ]]; then
        legacy_config="$config_dir/config.toml"
        if [[ -f "$legacy_config" && ! -L "$legacy_config" ]]; then
            hash=$(sha256sum < "$legacy_config")
            # The two stock config files shipped with local installs in v1.0–v1.3.
            case "${hash%% *}" in
                39da940947f30480721febac4609fac74fe1bff3f22b7eb0faa6d3808f6b3076|\
                a7c1730711045b5edf6fd6428ffd7dc80499e7073ca514e776d1de36cb1d5ee0)
                    rm -- "$legacy_config"
                    ;;
            esac
        fi
        legacy_theme="$config_dir/themes/nord.toml"
        if [[ ! -e "$legacy_config" && ! -L "$legacy_config" && ! -L "$config_dir/themes" &&
              -f "$legacy_theme" && ! -L "$legacy_theme" ]]; then
            hash=$(sha256sum < "$legacy_theme")
            if [[ "${hash%% *}" == cc980aa74f2d6d98e1e9742a932ad39742e6df9d43342ccc92396add9f73ad2b ]]; then
                rm -- "$legacy_theme"
            fi
        fi
        if [[ ! -L "$config_dir/themes" ]]; then
            remove_empty_dir "$config_dir/themes"
        fi
        remove_empty_dir "$config_dir"
    fi

check: (_cargo "check" "--all-targets" "--locked")

test: (_cargo "test" "--locked")

run *args="daemon": (_cargo "build" "--locked")
    "./{{build_dir}}/debug/volt" "$@"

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
    image=$(podman build --layers --quiet --tag localhost/volt-dev:fedora45 .)
    exec podman run --rm --userns=keep-id \
        --volume "$PWD:/workspace:ro,z" \
        --volume "$cache_dir/cargo:/cargo:rw,z" \
        --volume "$cache_dir/build:/build:rw,z" \
        --workdir /workspace \
        --env CARGO_HOME=/cargo \
        --env CARGO_TARGET_DIR=/build \
        "$image" cargo "$@"
