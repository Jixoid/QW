.PHONY: fmt clippy test audit deny ci

fmt:
	cargo fmt --all --check
clippy:
	cargo clippy --all-targets --all -- -D warnings
test:
	cargo test --all
audit:
	cargo audit
deny:
	cargo deny check --hide-inclusion-graph

ci: fmt clippy test audit deny
