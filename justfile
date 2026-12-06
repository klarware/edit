default:
    @just --list

fmt:
    cargo fmt --all

build:
    cargo build --workspace --all-targets

run *args:
    cargo run -p klar-edit -- {{args}}

tui *args:
    cargo run -p klar-edit -- --tui {{args}}

test:
    cargo test --workspace --all-targets -- -q

lint:
    cargo clippy --workspace --all-targets -- -D warnings

check:
    cargo fmt --all --check
    just lint
    just test

fuzz target="editor_commands":
    cargo +nightly fuzz run {{target}}
