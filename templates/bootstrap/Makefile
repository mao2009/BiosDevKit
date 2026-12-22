.PHONY: setup build test check

setup:
	@echo "setup: no host packages are installed by biosdevkit"

build:
	@test -f tests/fixtures/synthetic.json
	@echo "build: synthetic fixture present"

test: build
	sh tests/host/test_synthetic.sh

check: test
	@echo "check: ok"
