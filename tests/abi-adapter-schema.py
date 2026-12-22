#!/usr/bin/env python3
"""Synthetic platform ABI adapter shape tests; no hardware compatibility inference."""
import copy
import json
from pathlib import Path
import sys
from jsonschema import Draft202012Validator
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools'))
from abi_semantics import validate_semantics
schema = json.loads((ROOT / "schemas/abi-adapter-v2.schema.json").read_text())
Draft202012Validator.check_schema(schema)
v = Draft202012Validator(schema)
# v1 adapters stay structurally valid and keep the vocabulary-independent
# semantic checks; CPU width tables are no longer embedded in the tool.
v1_schema = json.loads((ROOT / "schemas/abi-adapter-v1.schema.json").read_text())
Draft202012Validator.check_schema(v1_schema)
v1 = Draft202012Validator(v1_schema)
for platform in ("pce", "mcd"):
    legacy = json.loads((ROOT / f"examples/abi-adapter-{platform}.synthetic.json").read_text())
    v1.validate(legacy)
    assert not validate_semantics(legacy), f"v1 {platform}"
    contradictory = copy.deepcopy(legacy)
    contradictory["flags"]["clobbered"].append(contradictory["flags"]["preserved"][0])
    assert validate_semantics(contradictory), f"v1 {platform}: contradictory flags accepted"
    # JSON numeric equality keeps 1.0 on the v1 path; a boolean must not be v1.
    numeric = copy.deepcopy(legacy)
    numeric["schema_version"] = 1.0
    assert not validate_semantics(numeric), f"v1 {platform}: numeric version rejected"
    boolean = copy.deepcopy(legacy)
    boolean["schema_version"] = True
    assert validate_semantics(boolean), f"v1 {platform}: boolean version treated as v1"
for platform in ("pce", "mcd", "arm60"):
    original = json.loads((ROOT / f"examples/abi-adapter-v2-{platform}.synthetic.json").read_text())
    v.validate(original)
    assert not validate_semantics(original), platform
    cases = [
        ("empty registers", lambda d: d.update(registers=[])),
        ("missing stack", lambda d: d.pop("stack")),
        ("missing return mechanism", lambda d: d["return_state"].pop("mechanism")),
        ("unknown flag", lambda d: d["flags"].update(unknown=1)),
        ("bad register width", lambda d: d["registers"][0].update(width_bits=0)),
        ("bad direction", lambda d: d["registers"][0].update(direction="unknown")),
        ("unknown register field", lambda d: d["registers"][0].update(unknown=1)),
    ]
    for name, fn in cases:
        doc = copy.deepcopy(original)
        fn(doc)
        assert not v.is_valid(doc), f"{platform}: accepted {name}"
    semantic_cases = [
        ("undeclared physical register", lambda d: d["registers"][0].update(physical="not_declared")),
        ("declared-width mismatch", lambda d: d["registers"][0].update(width_bits=d["register_widths"][d["registers"][0]["physical"]] + 1)),
        ("duplicate logical register", lambda d: d["registers"].append({**d["registers"][0], "physical": list(d["register_widths"])[1]})),
        ("contradictory flags", lambda d: d["flags"]["clobbered"].append(d["flags"]["preserved"][0])),
    ]
    for name, fn in semantic_cases:
        doc = copy.deepcopy(original)
        fn(doc)
        assert v.is_valid(doc), f"{platform}: structural schema unexpectedly rejected {name}"
        assert validate_semantics(doc), f"{platform}: semantics accepted {name}"
# Targeted negatives start from a valid v2 document so the asserted diagnostic
# can only come from the check under test.
valid_v2 = json.loads((ROOT / "examples/abi-adapter-v2-pce.synthetic.json").read_text())
for name, fn, expected in (
    ("registers not array", lambda d: d.update(registers=None), "registers must be array"),
    ("flags not object", lambda d: d.update(flags=[]), "flags must be object"),
    ("missing register widths", lambda d: d.pop("register_widths"), "missing register_widths"),
    ("missing cpu flags", lambda d: d.pop("cpu_flags"), "missing cpu_flags"),
    ("architecture not string", lambda d: d.update(architecture=None), "architecture must be string"),
):
    doc = copy.deepcopy(valid_v2)
    fn(doc)
    result = validate_semantics(doc)
    assert expected in result, f"{name}: expected {expected!r}, got {result!r}"

# The semantic entry point must return diagnostics, never TypeError, even if
# a future caller bypasses JSON Schema validation.
for malformed in (
    None, [], "not-an-adapter",
    {"architecture": "huc6280", "platform": "pce", "registers": None},
    {"architecture": "huc6280", "platform": "pce", "registers": [{"logical": [], "physical": "A", "width_bits": 8}]},
    {"architecture": "huc6280", "platform": "pce", "registers": [{"logical": "a", "physical": [], "width_bits": 8}]},
    {"architecture": "huc6280", "platform": "pce", "registers": [], "flags": {"preserved": [[]], "clobbered": []}},
    {"architecture": "m68000", "platform": "mcd", "registers": [], "flags": {"preserved": "I", "clobbered": []}},
):
    assert validate_semantics(malformed), f"accepted malformed semantic input: {malformed!r}"

for field in ("architecture", "platform"):
    for value in (None, [], {}, 23):
        malformed = {"architecture": "huc6280", "platform": "pce", "registers": [], "flags": {}}
        malformed[field] = value
        result = validate_semantics(malformed)
        assert result and isinstance(result, list), (field, value, result)
print("synthetic adapter schema and semantic negatives PASS")
