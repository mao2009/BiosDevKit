# 3DO XBUS trace checks

`biosdevkit validate-xbus-trace <trace.jsonl|->` checks a 3DO CLIO/XBUS trace
for two regressions found in the oss-3do-bios / 5DO / Opera comparison (issue
#54). It is a trace check, not a ROM heuristic: no BIOS image, game media or
emulator code is embedded, and the command does not claim to prove hardware
compatibility.

The input is the same **Trace Event v1** JSONL envelope used by
`validate-trace`. The shared validator runs first, so unknown envelope fields,
bad register types and non-monotonic `(run_id, stream_id)` sequences fail
closed. 3DO observations are carried in `details.kind`. The extension schema is
[`schemas/xbus-trace-v1.schema.json`](../schemas/xbus-trace-v1.schema.json).

## Event schema

Every line has the usual v1 fields (`schema_version`, `sequence`, `cpu`,
`event`, `registers`, `run_id`, `stream_id`) and a `details` object with a
`kind`:

| `details.kind` | Required fields | Meaning |
| --- | --- | --- |
| `dipir` | `dipir1`, `dipir2` | DIPIR latch snapshot for devices 0 and 1 |
| `cstat` | `value` | CLIO CSTAT write (a reset is `0x30`) |
| `mmio` | `access` (`read`/`write`), top-level `address`; optional `value`, `pc` | One CLIO/XBUS MMIO access |
| `xbus_command` | `bytes` (7 bytes); optional `sectors` | One XBUS command packet written to the FIFO |

Numbers may be JSON integers or hexadecimal strings (`"0x8000"`). Command
bytes are either seven space-separated hexadecimal pairs
(`"10 00 02 00 00 00 01"`) or a seven-element integer array.

Synthetic examples:

```jsonl
{"schema_version":1,"sequence":0,"cpu":"arm60","event":"device_event","registers":{},"details":{"kind":"dipir","dipir1":"0x8000","dipir2":"0x0"},"run_id":"xbus-synthetic","stream_id":"xbus-trace"}
{"schema_version":1,"sequence":1,"cpu":"arm60","event":"memory_write","registers":{},"address":"0x03400028","details":{"kind":"cstat","value":"0x30"},"run_id":"xbus-synthetic","stream_id":"xbus-trace"}
{"schema_version":1,"sequence":2,"cpu":"arm60","event":"memory_write","registers":{},"address":"0x03400580","details":{"kind":"mmio","access":"write","value":"0x0","pc":"0x03004B1C"},"run_id":"xbus-synthetic","stream_id":"xbus-trace"}
{"schema_version":1,"sequence":3,"cpu":"arm60","event":"device_event","registers":{},"details":{"kind":"xbus_command","bytes":"10 00 02 00 00 00 01","sectors":1},"run_id":"xbus-synthetic","stream_id":"xbus-trace"}
```

The complete fixtures are
[`examples/xbus-trace.fixed.synthetic.jsonl`](../examples/xbus-trace.fixed.synthetic.jsonl)
and
[`examples/xbus-trace.defective.synthetic.jsonl`](../examples/xbus-trace.defective.synthetic.jsonl).

## Rules

### rule-a: DIPIR CURRENT blocks XBUS FIFO access

An access to the CLIO FIFO command or data port (offsets `0x580` / `0x5C0`,
either a `mmio` event or an `xbus_command`) while DIPIR1 or DIPIR2 has the
CURRENT bit (`0x8000`) set is a failure. A `cstat` write with the clear-DIPIR
bit (`0x10`; the observed reset sequence is `0x30`, soft reset + clear) or a
`dipir` snapshot without CURRENT releases the latch.

### rule-b: READ sector count is big-endian in bytes 4..6

For a MEI READ packet (opcode `0x10`), the 24-bit sector count is
`bytes[4] << 16 | bytes[5] << 8 | bytes[6]`. If the event carries `sectors`,
bytes 4..6 must decode to that value: one sector is `00 00 01`, not
`01 00 00`. Without `sectors`, a non-zero byte 4 is rejected because it cannot
be a big-endian count in bytes 4..6 (65536 sectors or more).

## Output

```text
$ biosdevkit validate-xbus-trace examples/xbus-trace.fixed.synthetic.jsonl
3DO XBUS trace: PASS (5 events, 0 violations)

$ biosdevkit validate-xbus-trace examples/xbus-trace.defective.synthetic.jsonl
3DO XBUS trace: FAIL (3 events, 3 violations)
  line 2: rule-a: XBUS FIFO access at 0x034005C0 while DIPIR CURRENT is set (dipir1=0x8000, dipir2=0x0000)
  line 3: rule-a: XBUS FIFO access at 0x03400580 while DIPIR CURRENT is set (dipir1=0x8000, dipir2=0x0000)
  line 3: rule-b: XBUS READ sector count in bytes 4..6 is 0x010000 (65536), expected big-endian 0x000001 (1)
```

A failing trace exits non-zero. `-` reads standard input.

## Limitations

- The trace must identify a selected device for a narrower DIPIR check; at
  present CURRENT on either latch blocks FIFO access.
- The check validates the supplied trace. It cannot prove the trace is
  complete, that a ROM produced it, or that unrelated 3DO software is
  compatible.
- This repository has no separate `validate-3do` ROM profile, so the command
  is a standalone 3DO trace check rather than an addition to an existing
  profile binary. It reuses the shared Trace Event v1 ingestion path.
