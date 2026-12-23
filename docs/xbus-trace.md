# 3DO XBUS trace checks

`biosdevkit validate-xbus-trace <trace.jsonl|->` checks a 3DO CLIO/XBUS trace
for regressions found in the oss-3do-bios / 5DO / Opera comparison (issue
#54). It is a trace check, not a ROM heuristic: no BIOS image, game media or
emulator code is embedded, and the command does not claim to prove hardware
compatibility.

The input is the same **Trace Event v1** JSONL envelope used by
`validate-trace`. The shared validator runs first, so unknown envelope fields,
bad register types and non-monotonic `(run_id, stream_id)` sequences fail
closed. 3DO observations are carried in `details.kind`. The extension schema is
[`schemas/xbus-trace-v1.schema.json`](../schemas/xbus-trace-v1.schema.json).

The rules are platform-generic: they describe CLIO/XBUS behaviour and 3DO boot
cells, not one particular BIOS build.

## Event schema

Every line has the usual v1 fields (`schema_version`, `sequence`, `cpu`,
`event`, `registers`, `run_id`, `stream_id`) and a `details` object with a
`kind`:

| `details.kind` | Required fields | Optional fields | Meaning |
| --- | --- | --- | --- |
| `dipir` | `dipir1`, `dipir2` | `poll` | DIPIR latch snapshot for devices 0 and 1 |
| `cstat` | `value` | | CLIO CSTAT write (a reset is `0x30`) |
| `mmio` | `access` (`read`/`write`), top-level `address` | `value`, `pc` | One CLIO/XBUS MMIO access |
| `xbus_command` | `bytes` (7 bytes) | `opcode`, `sectors`, `msf` | One XBUS command packet written to the FIFO |
| `xbus_reply` | `status` | `bytes` | One reply read back from the FIFO |
| `boot_cell` | `cell`, `value` | | One word of the shared boot-cell page |
| `warm_reset` | `cstat` | | The warm-reset handshake observed after a reset |

Numbers may be JSON integers or hexadecimal strings (`"0x8000"`). Command
bytes are either seven space-separated hexadecimal pairs
(`"10 00 02 00 00 00 01"`) or a seven-element integer array. `msf` is the
binary `minute:second:frame` form with decimal components.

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
The fixed fixture exercises every event kind and passes; the defective fixture
triggers every rule.

## DIPIR state model

- `dipir1` and `dipir2` are 16-bit fields; anything above `0xFFFF` is a
  malformed event.
- CURRENT is bit `0x8000` in either field.
- A plain `dipir` snapshot replaces the latch bits.
- A `dipir` snapshot with `"poll": true` models a POLL write: if CURRENT is
  present it latches, and a later plain snapshot does not release it.
- A CSTAT write with the clear bit (`0x10`; the observed reset sequence is
  `0x30`, soft reset + clear) drops every latch and arms the post-reset
  re-check.
- A `warm_reset` also drops the latches.

## Rules

### rule-a: DIPIR CURRENT blocks XBUS FIFO access

An access to the CLIO FIFO command or data port (offsets `0x580` / `0x5C0`,
either a `mmio` event, an `xbus_command` or an `xbus_reply`) while DIPIR1 or
DIPIR2 has CURRENT set is a failure.

### rule-b: READ sector count is big-endian in bytes 4..6

For a MEI READ packet (opcode `0x10`), the 24-bit sector count is
`bytes[4] << 16 | bytes[5] << 8 | bytes[6]`. If the event carries `sectors`,
bytes 4..6 must decode to that value: one sector is `00 00 01`, not
`01 00 00`. Without `sectors`, a non-zero byte 4 is rejected because it cannot
be a big-endian count in bytes 4..6 (65536 sectors or more).

### rule-c: CURRENT must not survive a reset

After a CSTAT reset clears the latch, the next `dipir` snapshot must not still
report CURRENT. CURRENT before a reset is legal; CURRENT after one means the
reset did not take effect or the snapshot is stale.

### rule-d: MEI READ decode is in range and consistent

A READ must ask for at least one sector and at most `0xFFFFFF` (the 24-bit
maximum). The optional `msf` field is decoded as
`((minute * 60) + second) * 75 + frame` and must equal `sectors` when that field
is present, otherwise the packet count. Seconds must be below 60 and frames
below 75. Components are binary decimal integers, not BCD or hexadecimal.

### rule-e: FIFO request/reply framing

`xbus_command` and `xbus_reply` events form request/reply pairs:

- a reply, or a data-port read, without an outstanding command is a failure;
- a second command before the first reply is a failure.

Raw `mmio` events do not open a request; the packet-level events do.

### rule-f: warm-reset handshake

A `warm_reset` event requires the recorded boot cells to be coherent:

- boot cell `0x34` holds the sentinel `0xB00710AD`;
- boot cell `0x40` holds a continuation inside the boot ROM
  (`0x03000000..0x03100000`) and 4-byte aligned;
- the recorded CSTAT carries the `0x40` warm-reset marker;
- the handshake is one-shot: a second `warm_reset` in the same trace fails.

The sentinel and cell meanings come from the 3DO boot-cell layout shared with
the disc OS (`0x34` sentinel, `0x40` pending resident reset continuation).

## Output

```text
$ biosdevkit validate-xbus-trace examples/xbus-trace.fixed.synthetic.jsonl
3DO XBUS trace: PASS (10 events, 0 violations)

$ biosdevkit validate-xbus-trace examples/xbus-trace.defective.synthetic.jsonl
3DO XBUS trace: FAIL (12 events, 18 violations)
  line 2: rule-a: XBUS FIFO access at 0x034005C0 while DIPIR CURRENT is set (dipir1=0x8000, dipir2=0x0000)
  line 2: rule-e: FIFO data read at 0x034005C0 without an outstanding command
  ...
```

A failing trace exits non-zero. `-` reads standard input.

## Limitations

- The trace identifies latches per device field but not which device is
  selected; CURRENT on either latch blocks FIFO access.
- NVRAM structure and the disc-swap sequence are **not** validated: the event
  schema has no NVRAM image, block checksum, partition, or disc-change event,
  so a trace cannot express them yet. Adding them requires new event kinds and
  a documented layout, not just a fixture.
- The check validates the supplied trace. It cannot prove the trace is
  complete, that a ROM produced it, or that unrelated 3DO software is
  compatible.
- This repository has no separate `validate-3do` ROM profile in this branch,
  so the command is a standalone 3DO trace check rather than an addition to an
  existing profile binary. It reuses the shared Trace Event v1 ingestion path.
