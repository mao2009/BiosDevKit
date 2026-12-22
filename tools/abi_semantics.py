"""Conservative synthetic ABI consistency checks; not evidence of runtime ABI behavior."""

REGISTER_WIDTHS_FIELD = "register_widths"
CPU_FLAGS_FIELD = "cpu_flags"


def _is_positive_int(value):
    return isinstance(value, int) and not isinstance(value, bool) and value >= 1


def _extract_register_widths(doc):
    """Return (widths_dict_or_None, errors_list) for canonical field."""
    value = doc.get(REGISTER_WIDTHS_FIELD)
    if value is None:
        return None, [f"missing {REGISTER_WIDTHS_FIELD}"]
    if not isinstance(value, dict):
        return None, [f"{REGISTER_WIDTHS_FIELD} must be object"]
    if not value:
        return None, [f"{REGISTER_WIDTHS_FIELD} must not be empty"]
    widths = {}
    errors = []
    for key, val in value.items():
        if not isinstance(key, str) or not key:
            errors.append(f"invalid register name in {REGISTER_WIDTHS_FIELD}")
            continue
        if not _is_positive_int(val):
            errors.append(f"invalid width for {key}: expected positive integer")
            continue
        widths[key] = val
    if errors:
        return None, errors
    return widths, []


def _extract_cpu_flags(doc):
    value = doc.get(CPU_FLAGS_FIELD)
    if value is None:
        return None, [f"missing {CPU_FLAGS_FIELD}"]
    if not isinstance(value, list):
        return None, [f"{CPU_FLAGS_FIELD} must be array"]
    flags = []
    errors = []
    seen = set()
    if not value:
        errors.append(f"{CPU_FLAGS_FIELD} must not be empty")
    for item in value:
        if not isinstance(item, str) or not item:
            errors.append(f"invalid flag in {CPU_FLAGS_FIELD}")
            continue
        if item in seen:
            errors.append(f"duplicate flag: {item}")
            continue
        seen.add(item)
        flags.append(item)
    if errors:
        return None, errors
    return set(flags), []


def validate_semantics(doc):
    """Return structural-independent adapter consistency problems.

    For v2 adapters the CPU vocabulary comes from the adapter document.
    v1 adapters are legacy: only vocabulary-independent checks run, because
    CPU register tables are no longer embedded in this shared tool.
    """
    errors = []
    if not isinstance(doc, dict):
        return ["adapter must be object"]
    architecture = doc.get("architecture")
    platform = doc.get("platform")
    if not isinstance(architecture, str) or not architecture:
        errors.append("architecture must be string")
    if not isinstance(platform, str) or not platform:
        errors.append("platform must be string")

    version = doc.get("schema_version")
    if isinstance(version, int) and not isinstance(version, bool) and version == 1:
        widths, flags_vocab = None, None
    else:
        widths, width_errors = _extract_register_widths(doc)
        errors.extend(width_errors)
        flags_vocab, flag_errors = _extract_cpu_flags(doc)
        errors.extend(flag_errors)

    seen = set()
    registers = doc.get("registers", [])
    if not isinstance(registers, list):
        errors.append("registers must be array")
        registers = []
    by_physical = {}
    for reg in registers:
        if not isinstance(reg, dict):
            errors.append("register must be object")
            continue
        logical = reg.get("logical")
        if not isinstance(logical, str) or not logical:
            errors.append("logical register must be string")
        else:
            if logical in seen:
                errors.append(f"duplicate logical register: {logical}")
            seen.add(logical)
        physical = reg.get("physical")
        if not isinstance(physical, str) or not physical:
            errors.append("physical register must be string")
            continue
        width_bits = reg.get("width_bits")
        if not _is_positive_int(width_bits):
            errors.append(f"invalid width for {physical}: expected positive integer")
            continue
        if widths is not None:
            expected = widths.get(physical)
            if expected is None:
                errors.append(f"unknown CPU register: {physical}")
            elif width_bits != expected:
                errors.append(f"invalid width for {physical}: expected {expected}")
        if physical in by_physical and by_physical[physical] != width_bits:
            errors.append(f"inconsistent declared width for {physical}")
        by_physical[physical] = width_bits

    flags = doc.get("flags", {})
    if not isinstance(flags, dict):
        errors.append("flags must be object")
        flags = {}
    sets = {}
    for key in ("preserved", "clobbered"):
        values = flags.get(key, [])
        if not isinstance(values, list) or any(not isinstance(v, str) or not v for v in values):
            errors.append(f"flags.{key} must be array of strings")
            sets[key] = set()
        else:
            sets[key] = set(values)
    # uniqueness within each set is inherent (set), but duplicate in source? check raw list uniqueness
    for key in ("preserved", "clobbered"):
        values = flags.get(key, [])
        if isinstance(values, list) and all(isinstance(v, str) for v in values):
            if len(values) != len(set(values)):
                errors.append(f"duplicate flag in flags.{key}")
    both = sets.get("preserved", set()) & sets.get("clobbered", set())
    if both:
        errors.append(f"flags both preserved and clobbered: {sorted(both)}")
    if flags_vocab is not None:
        for key in ("preserved", "clobbered"):
            for value in sets.get(key, set()):
                if value not in flags_vocab:
                    errors.append(f"unknown flag: {value}")
    return errors
