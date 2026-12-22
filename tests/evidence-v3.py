#!/usr/bin/env python3
"""Validate Test Evidence v3 NOT_RUN schema, fixture, and fail-closed negatives."""
import json
from pathlib import Path
from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
schema = json.loads((ROOT / "schemas/test-evidence-v3.schema.json").read_text(encoding="utf-8"))
Draft202012Validator.check_schema(schema)
validator = Draft202012Validator(schema)
fixture = json.loads((ROOT / "examples/test-evidence-v3.synthetic.json").read_text(encoding="utf-8"))
validator.validate(fixture)
assert fixture["result"] == "NOT_RUN"

# invalid schema version
wrong = dict(fixture, schema_version=2)
assert not validator.is_valid(wrong)

# NOT_RUN requires a non-whitespace reason
for reason in (None, "", "   "):
    invalid = dict(fixture, result="NOT_RUN")
    if reason is not None:
        invalid["reason"] = reason
    else:
        invalid.pop("reason", None)
    assert not validator.is_valid(invalid), (reason,)

# NOT_RUN reason vocabulary, identifiers and revision form are pinned by the schema.
for bad in (
    dict(fixture, reason="CRASH"),
    dict(fixture, source_revision="synthetic"),
    dict(fixture, test_id="evil\nPASS"),
):
    assert not validator.is_valid(bad), bad

# A PASS result remains schema-valid (reason optional).
passing = dict(fixture, result="PASS")
passing.pop("reason", None)
assert validator.is_valid(passing)

# v1/v2 fixtures must not be silently interpreted as v3
for name in ("examples/test-evidence.synthetic.json", "examples/test-evidence-v2.synthetic.json"):
    old = json.loads((ROOT / name).read_text(encoding="utf-8"))
    assert not validator.is_valid(old), name

print("v3 NOT_RUN schema and synthetic negative tests PASS")
