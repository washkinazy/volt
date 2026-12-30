build:
    cargo build --release --locked --target-dir target

install: build
    set -eu; \
    case "${XDG_CONFIG_HOME:-}" in \
        /*) config_dir="$XDG_CONFIG_HOME/volt" ;; \
        *) config_dir="$HOME/.config/volt" ;; \
    esac; \
    seed_config() { \
        if [ ! -e "$2" ] && [ ! -L "$2" ]; then \
            (set -C; cat "$1" > "$2"); \
        fi; \
    }; \
    mkdir -p -- "$config_dir/themes"; \
    seed_config config.example.toml "$config_dir/config.toml"; \
    seed_config themes/nord.toml "$config_dir/themes/nord.toml"
    install -Dm755 target/release/volt "$HOME/.local/bin/volt"

uninstall:
    rm -f -- "$HOME/.local/bin/volt"
