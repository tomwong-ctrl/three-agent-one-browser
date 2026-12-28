.PHONY: test build

test:
	cargo test --locked --release -- --skip render_regression_suite

build:
	cargo build --release --locked --bin one-agent-one-browser
