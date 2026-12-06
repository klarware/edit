set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

default:
    @just --list

fmt:
    cargo fmt --all

build:
    cargo build --workspace --all-targets

build-win:
    cargo build -p klar-edit --target x86_64-pc-windows-gnu

build-win-release:
    cargo build -p klar-edit --release --target x86_64-pc-windows-gnu

install:
    cargo install --path crates/klar-edit

run *args:
    cargo run -p klar-edit -- {{args}}

run-win *args: build-win
    ./target/x86_64-pc-windows-gnu/debug/klar-edit.exe {{args}}

run-win-release *args: build-win-release
    ./target/x86_64-pc-windows-gnu/release/klar-edit.exe {{args}}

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
