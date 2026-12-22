#!/bin/sh
set -eu

test -f tests/fixtures/synthetic.json
test -f project.json

echo "host test passed"
