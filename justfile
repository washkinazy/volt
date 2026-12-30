build:
    cargo build --release --locked --target-dir target

install: build
    install -Dm755 target/release/volt "$HOME/.local/bin/volt"

uninstall:
    rm -f -- "$HOME/.local/bin/volt"
