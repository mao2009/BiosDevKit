"""Conservative synthetic ABI consistency checks; not evidence of runtime ABI behavior."""

REGISTER_VOCAB_FIELDS = (
    "register_widths",
    "cpu_registers",
    "register_file",
    "cpu_register_widths",
    "register_vocabulary",
    "registers_vocabulary",
)

FLAG_VOCAB_FIELDS = (
    "cpu_flags",
    "flags_vocabulary",
)


def _width_from_item(item):
    if not isinstance(item, dict):
        return None
    width = item.get("width_bits")
    if isinstance(width, bool) or not isinstance(width, int):
        return None
    if width < 1:
        return None
    name = item.get("name")
    if not isinstance(name, str) or not name:
        name = item.get("register")
    if not isinstance(name, str) or not name:
        name = item.get("physical")
    if not isinstance(name, str) or not name:
        return None
    return name, width


def _extract_register_widths(doc):
    """Return dict of declared register name -> width, or None if no vocabulary."""
    candidates = []
    for field in REGISTER_VOCAB_FIELDS:
        value = doc.get(field)
        if value is not None:
            candidates.append(value)
    for container in ("cpu", "vocabulary"):
        obj = doc.get(container)
        if isinstance(obj, dict):
            for field in ("registers", "register_widths", "register_file"):
                value = obj.get(field)
                if value is not None:
                    candidates.append(value)
    for value in candidates:
        result = {}
        ok = False
        if isinstance(value, dict):
            # mapping form: name -> width
            mapping_ok = True
            for k, v in value.items():
                if not isinstance(k, str) or not k:
                    mapping_ok = False
                    break
                if isinstance(v, bool) or not isinstance(v, int) or v < 1:
                    mapping_ok = False
                    break
            if mapping_ok and value:
                return {k: v for k, v in value.items()}
            # nested container with a "registers" list
            nested = value.get("registers") if isinstance(value.get("registers"), (list, dict)) else None
            if nested is not None:
                candidates.append(nested)
                continue
            # array of objects inside dict under any key
            for v in value.values():
                if isinstance(v, list):
                    candidates.append(v)
            continue
        if isinstance(value, list):
            parsed = {}
            all_ok = True
            if not value:
                continue
            for item in value:
                got = _width_from_item(item)
                if got is None:
                    all_ok = False
                    break
                name, width = got
                parsed[name] = width
            if all_ok and parsed:
                return parsed
    return None


def _extract_flags(doc):
    candidates = []
    for field in FLAG_VOCAB_FIELDS:
        value = doc.get(field)
        if value is not None:
            candidates.append(value)
    for container in ("cpu", "vocabulary"):
        obj = doc.get(container)
        if isinstance(obj, dict):
            value = obj.get("flags")
            if value is not None:
                candidates.append(value)
    for value in candidates:
        if isinstance(value, list) and all(isinstance(v, str) and v for v in value):
            return set(value)
    return None


def validate_semantics(doc):
    """Return structural-independent CPU register/flag consistency problems."""
    errors = []
    if not isinstance(doc, dict):
        return ["adapter must be object"]
    architecture = doc.get("architecture")
    platform = doc.get("platform")
    if not isinstance(architecture, str):
        return ["architecture must be string"]
    if not isinstance(platform, str):
        return ["platform must be string"]
    widths = _extract_register_widths(doc)
    flags_vocab = _extract_flags(doc)

    seen = set()
    registers = doc.get("registers", [])
    if not isinstance(registers, list):
        return errors + ["registers must be array"]
    for reg in registers:
        if not isinstance(reg, dict):
            errors.append("register must be object")
            continue
        logical = reg.get("logical")
        if not isinstance(logical, str):
            errors.append("logical register must be string")
            continue
        if logical in seen:
            errors.append(f"duplicate logical register: {logical}")
        seen.add(logical)
        physical = reg.get("physical")
        if not isinstance(physical, str):
            errors.append("physical register must be string")
            continue
        width_bits = reg.get("width_bits")
        if widths is not None:
            expected = widths.get(physical)
            if expected is None:
                errors.append(f"unknown CPU register: {physical}")
            elif isinstance(width_bits, bool) or not isinstance(width_bits, int):
                errors.append(f"invalid width for {physical}: expected {expected}")
            elif width_bits != expected:
                errors.append(f"invalid width for {physical}: expected {expected}")
        if isinstance(width_bits, bool) or not isinstance(width_bits, int) or width_bits < 1:
            errors.append(f"invalid width for {physical}: expected positive integer")
    # declared-width consistency across repeated physical registers in mapping
    by_physical = {}
    for reg in registers:
        if not isinstance(reg, dict):
            continue
        physical = reg.get("physical")
        width_bits = reg.get("width_bits")
        if not isinstance(physical, str):
            continue
        if isinstance(width_bits, bool) or not isinstance(width_bits, int):
            continue
        if physical in by_physical and by_physical[physical] != width_bits:
            errors.append(f"inconsistent declared width for {physical}")
        by_physical[physical] = width_bits

    flags = doc.get("flags", {})
    if not isinstance(flags, dict):
        return errors + ["flags must be object"]
    sets = {}
    for key in ("preserved", "clobbered"):
        values = flags.get(key, [])
        if not isinstance(values, list) or any(not isinstance(v, str) for v in values):
            errors.append(f"flags.{key} must be array of strings")
            sets[key] = set()
        else:
            sets[key] = set(values)
    both = sets.get("preserved", set()) & sets.get("clobbered", set())
    if both:
        errors.append(f"flags both preserved and clobbered: {sorted(both)}")
    if flags_vocab is not None:
        for key in ("preserved", "clobbered"):
            for value in sets.get(key, set()):
                if value not in flags_vocab:
                    errors.append(f"unknown flag: {value}")
    return errors
