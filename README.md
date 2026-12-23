# BiosDevKit

Open-source BIOS development and compatibility testing toolkit.

BiosDevKit aims to provide architecture-neutral tooling for BIOS contract validation, firmware artifact provenance, test evidence, and differential trace comparison.

## Targets

- PC Engine CD-ROM² / Super CD-ROM² (planned adapter)
- Sega Mega-CD (planned adapter)
- Sega Saturn (planned adapter)

This project does **not** bundle proprietary BIOS images, commercial game ROMs, or copyrighted firmware data. A test passing does not imply system-wide compatibility.

## 3DO XBUS trace checks

`biosdevkit validate-xbus-trace <trace.jsonl|->` validates a 3DO CLIO/XBUS
trace carried in the Trace Event v1 JSONL envelope. It flags XBUS FIFO
command/data accesses while a DIPIR CURRENT latch is set, MEI READ packets
whose sector count is not big-endian in command bytes 4..6 or is out of range,
FIFO request/reply framing errors, and an incoherent warm-reset handshake. The
schema is
[`schemas/xbus-trace-v1.schema.json`](schemas/xbus-trace-v1.schema.json), with
synthetic fixtures under `examples/xbus-trace.*.synthetic.jsonl`. See
[docs/xbus-trace.md](docs/xbus-trace.md) for the event fields, rules and
limitations. No BIOS or game data is required.

## Roadmap

1. Establish Rust CLI and continuous integration.
2. Define machine-readable, versioned BIOS API contracts.
3. Add firmware artifact hashes and test evidence reports.
4. Add reference-vs-implementation trace comparisons.
5. Build per-platform adapters without placing platform specifics in the core.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Prefer one focused issue and one draft PR per change; test and review before merging.

## Status

Early bootstrap. No BIOS compatibility claims are made.
