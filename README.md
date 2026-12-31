# OAAT — Open Advanced Audio Transport

[![CI](https://github.com/renesenses/oaat/actions/workflows/ci.yml/badge.svg)](https://github.com/renesenses/oaat/actions)
[![Spec: Community Specification License 1.0](https://img.shields.io/badge/Spec-Community_Spec_1.0-brightgreen.svg)](LICENSE.md)
[![Implementation: Apache 2.0](https://img.shields.io/badge/Implementation-Apache_2.0-brightgreen.svg)](LICENSE)

A multi-room network audio streaming protocol designed for bit-perfect
playback: an **open specification**, free to implement, with an
**open-source** reference implementation.

OAAT addresses the same need as Roon's RAAT: carrying audio from a music
server to network audio devices, alone or in synchronised groups. **What the
protocol allows and what today's software actually does are two different
things.** This page keeps them apart: the specification is described under
*Protocol*, and what the current Tune software does, system by system, is
under *Software status*. Read the [known issue](#known-issue-sample-correction-in-single-zone-playback-macos-and-windows)
before relying on bit-perfect playback on macOS or Windows.

## Protocol

The specification ([RFC 0.4.0, draft](docs/rfc.md), `protocol_version` 1)
provides:

- **Bit-perfect transport** — PCM up to 768 kHz / 32-bit and native DSD up to
  DSD512 on the wire; an endpoint that accepts a format commits to delivering
  those exact samples to the DAC
- **Multi-room sync** — PTS-scheduled playback start and endpoint-initiated,
  PTP-inspired clock sync. Sample-accurate synchronisation is a design goal;
  figures will be published after end-to-end hardware validation
- **Loss resilience** — XOR FEC with in-order delivery and exact-length
  single-loss recovery (Wi-Fi)
- **Format negotiation** — accept/counter/reject; the accept is sent when the
  DAC is actually open, so the play-delay lead time is real
- **Gapless playback** — seamless track transitions with format change detection
- **Health reporting** — periodic `stream_stats` (buffer, drift, losses,
  bit-perfect flag) from endpoint to controller
- **Zero-config discovery** — mDNS/DNS-SD `_oaat._tcp`, no manual setup
- **Rust-first** — zero-copy wire format, async I/O, ~1500 LOC for a
  conforming endpoint

**Clock.** In RFC 0.4.0 the controller is the clock master: each endpoint
compares its playback position with the controller's clock and compensates
the drift of its DAC by skipping or repeating frames (§6.6). This conflicts
with the bit-perfect commitment of §5.3, and it is what causes the known
issue below. OAAT 1.0 changes it: see [Direction](#direction-oaat-10).

## Status

Latest release: **v0.2.9**. Specification: **RFC 0.4.0 (draft)**,
`protocol_version` 1. Implemented: multi-room zones, DSD & FLAC transport,
TLS (TOFU), dynamic groups, PTS-scheduled starts, drift servo, FEC
end-to-end, native-format output path, stream health reporting — with the
limits listed under *Software status* and *Known issue*.

Read the full [RFC specification](docs/rfc.md).

## Known issue: sample correction in single-zone playback (macOS and Windows)

**What happens.** The drift servo of the reference endpoint runs as soon as
playback starts, even when the endpoint plays alone and does not need to
stay in step with any other room. Its tolerance (0.5 ms) is smaller than the
step at which the audio position is measured on cpal outputs (one audio
callback, about 11 ms with 512-frame buffers). The servo therefore sees an
error almost every second, even without any real drift, and drops or repeats
up to 2 frames per 480-frame packet, without crossfade.

**Effect on the sound.** Samples are modified, so playback is **not
bit-perfect**, and the discontinuities can be heard as crackling. On a bench
(reference endpoint code, macOS, 30 s, no network), about 50 discontinuities
per second were measured with the servo on, none with it off.

**Who is affected.**

| Software | macOS | Windows | Linux |
|---|---|---|---|
| Tune Player 1.0.0 and 1.0.1 (built-in OAAT receiver) | affected (heard) | same code, not yet measured | not affected |
| Tune Endpoint 1.0.0 and 1.0.1 | same code, not yet measured | same code, not yet measured | not affected |
| `tune-bridge endpoint` (this repository, v0.2.x) | same code, not yet measured | same code, not yet measured | not affected |
| Third-party endpoints built on `oaat-endpoint` with `CpalOutput` and the reference servo loop | likely affected | likely affected | depends on the output |

Linux is not affected: the direct ALSA output used there cannot apply this
correction.

**Fix.** In progress: outside a group, no synchronisation code path will be
able to drop, repeat or shift a sample. The fix will ship in an upcoming
release of Tune Player, Tune Endpoint and this repository; no date is
promised here. Until then, prefer a Linux endpoint where bit-perfect output
matters.

**Who must update.** Users of Tune Player or Tune Endpoint on macOS or
Windows: install the fixed release when it is published. Manufacturers who
embed `oaat-endpoint`: update to the fixed release, or make sure your servo
does not run outside a group.

## Software status

What the current Tune software does, as opposed to what the protocol allows.
Versions: Tune Player 1.0.1 and Tune Endpoint 1.0.1, both built on this
repository at v0.2.9. **Measured** means observed on real hardware;
everything else comes from code review and has not been measured yet.

| | macOS | Windows | Linux |
|---|---|---|---|
| Output mode | shared (cpal); no Hog Mode | shared (cpal); no WASAPI exclusive, no ASIO | direct ALSA device |
| DAC sample rate follows the stream | **no** — measured on Tune Player: DAC stayed at 44.1 kHz for a 48 kHz stream, the OS resampled | not guaranteed (shared mode) | opened at the stream rate |
| Bit-perfect | **no** — measured on Tune Player (floating-point path, `bit_perfect_path=false`); not guaranteed for Tune Endpoint | not guaranteed (shared mode) | integer path; not measured |
| Single-zone sample correction | **yes** (known issue) | yes (known issue) | no |
| Capabilities announced | fixed defaults (192 kHz / 24-bit / 2 ch), not read from the DAC | same | same; Tune Endpoint can override them in its configuration |
| Native DSD | none | none | Tune Endpoint only, opt-in (off by default); Tune Player: none |
| DoP | not implemented | not implemented | not implemented |
| Volume | software | software | software; hardware volume (ALSA mixer) opt-in in Tune Endpoint |

On every system:

- if the configured DAC cannot be found, the endpoint falls back to the
  default output and only logs it;
- an output error during playback is logged but not reported to the server;
- the endpoint reports its health counters (drift, corrections, underruns,
  bit-perfect flag) to the server, but Tune does not display them yet.

The protocol permits all of these to be done better (format counter-offer
when the DAC is fixed at another rate, DSD up to DSD512, exact samples); the
software does not do it yet. Bringing Tune Player and Tune Endpoint to the
same output handling as Tune Server's local outputs, exclusive mode
included, is planned work.

## Direction: OAAT 1.0

Decided, no date promised:

- **Single zone: the DAC owns the clock.** The server sends at the pace of
  the DAC; no sample is dropped, repeated or resampled by the endpoint.
- **Groups:** one reference DAC; the other endpoints follow it by fine
  resampling. The bit-perfect state is reported zone by zone.
- **Specification:** `docs/rfc.md` will be updated accordingly, the
  contradiction between §5.3 (exact samples) and §6.6 (skip/duplicate) will
  be removed, and both rules will be added to the conformance tests.
- **Versioning:** the next release is **OAAT 1.0**. The protocol number
  stays at **1**; new behaviour is negotiated through announced
  capabilities (`hello.features` / `hello_ack.features`), which older peers
  ignore. A receiver that is not updated keeps working.
- **Compatibility:** Tune Server keeps working with OAAT receivers
  **v0.2.6 and later, at least until the end of 2027**, and tests them with
  every release. A receiver that has not been updated keeps its known
  limits; Tune Server will say so on the zone and offer the update, without
  blocking playback.

| OAAT release | Protocol version | Tune Server |
|---|---|---|
| v0.2.6 – v0.2.9 | 1 | supported at least until the end of 2027 |
| 1.0 (upcoming) | 1 (+ announced capabilities) | 1.0.3 and later (planned) |

OAAT is meant to be embedded in devices that are rarely updated: after 1.0,
protocol changes will be rare, and backward compatibility comes first.

## Crates

| Crate | Description |
|-------|-------------|
| `oaat-core` | Core types, wire format (incl. FEC), protocol messages, clock sync, codec |
| `oaat-endpoint` | Endpoint SDK: transport, mDNS, HAL trait, SharedClock/PtsTracker, cpal output |
| `oaat-controller` | Controller: transport, mDNS browsing, zone manager, clock responder |
| `oaat-cli` | CLI (`tune-bridge`): `endpoint`, `controller`, `multiroom`, `discover` |
| `oaat-test` | Protocol conformance test tool |

## Architecture

```
┌─────────────┐         TCP (control)          ┌──────────────┐
│             │◄──────────────────────────────►│              │
│  Controller │         UDP (audio)            │   Endpoint   │
│   (server)  │──────────────────────────────►│  (renderer)  │
│             │         UDP (clock sync)       │              │
│             │◄──────────────────────────────►│              │
└─────────────┘                                └──────────────┘
     :9740 TCP control        :9741 UDP audio        :9742 UDP clock
```

## Quick Start

```bash
cargo build --workspace
cargo test --workspace    # 73 tests
```

```bash
# Terminal 1: start an endpoint with audio output
tune-bridge endpoint --name "Living Room DAC"

# Terminal 2: stream a 440Hz sine wave
tune-bridge controller --target 127.0.0.1:9740 --freq 440 --duration 5

# Multi-room, PTS-scheduled start, with FEC
tune-bridge multiroom 192.168.1.10:9740 192.168.1.11:9740 --duration 10 --fec 8

# Discover endpoints / test conformance
tune-bridge discover --timeout 5
oaat-test 192.168.1.50:9740
```

## Features

Status of the reference implementation in this repository. "Done" means
implemented and tested in code; it does not mean the result has been
validated on every system — see *Software status* and *Known issue*.

| Feature | Status |
|---------|--------|
| TCP control + UDP audio transport | Done |
| mDNS zero-config discovery | Done |
| Format negotiation (accept = device ready) | Done; counter-offer when the DAC is fixed at another rate: not yet on macOS/Windows |
| Gapless playback (same format + reformat) | Done |
| Multi-room zones, dynamic join/leave, per-device volume | Done |
| Endpoint-initiated clock sync + controller responder | Done |
| PTS-scheduled playback start | Done |
| Drift servo (content position, jump resync, rebase) | Implemented — **known issue**: also runs in single-zone playback and modifies samples on macOS/Windows; to be redesigned in OAAT 1.0 |
| FEC end-to-end (XOR parity, exact-length recovery) | Done |
| Native-format output path | Implemented; bit-perfect not achieved on macOS (measured on Tune Player), not guaranteed on Windows |
| DSD native + FLAC compressed transport | Transport done; native DSD output on Linux (ALSA) only |
| TLS 1.3 (TOFU) / PSK auth | Done |
| stream_stats health reporting | Done (sent by the endpoint; not yet shown to the user by Tune) |
| Endpoint release (host hands the DAC to another source) | Done |
| Conformance test tool | Done; single-zone "no sample modified" rule to be added for 1.0 |
| CI (GitHub Actions, Linux + macOS) | Done |
| Tune server integration | Done |

## Comparison

**Protocol level only.** This table compares specifications, not the sound
of today's software: for what Tune Player and Tune Endpoint actually do, see
*Software status*. OAAT and RAAT have not yet been compared on the same DAC;
a comparison bench is planned.

The RAAT column comes from Roon's public documentation,
[*RAAT (Roon Advanced Audio Transport)*](https://help.roonlabs.com/portal/en/kb/articles/raat),
not from a measurement of ours. Where that page says nothing, the cell says
"not stated there"; it does not mean RAAT lacks the feature.

| Feature | OAAT (RFC 0.4.0) | RAAT (Roon documentation) | DLNA | AirPlay 2 | OpenHome |
|---------|------|------|------|-----------|----------|
| Spec license | Community Spec 1.0* | Proprietary | UPnP Forum | Apple | BSD |
| Implementation license | Apache 2.0** | Proprietary | Varies | Apple | BSD |
| Clock master | Controller today; DAC in single zone from OAAT 1.0 | Audio device ("audio devices must own the audio clock") | — | — | — |
| Drift compensation | Endpoint skips/repeats frames (§6.6); none needed in single zone from 1.0 | Not needed: the DAC sets the pace of streaming | — | — | — |
| Bit-perfect | Required by the spec when a format is accepted; see Known issue for today's software | Not stated there | Depends | No | Yes |
| DSD native | Up to DSD512 on the wire | Not stated there | DoP only | No | DoP |
| Multi-room sync | PTS start + clock sync; figures pending hardware validation | Target "within 1 ms" | None | Apple | Limited |
| Gapless | Yes | Not stated there | Unreliable | Yes | Yes |
| Format negotiation | Accept / counter / reject | Not described there | Manual | Fixed | Limited |
| Open source | Yes | No | Yes | Reverse-eng | Yes |
| Endpoint LOC | ~1500 | N/A | ~5000+ | N/A | ~3000+ |
| Public conformance tool | Yes (`oaat-test`) | Not stated there | No | No | No |

## License

**Two different things, two different licences.**

\* **The protocol specification** (`docs/rfc.md`) is an open standard under
the [Community Specification License 1.0](LICENSE.md)
([full text](Community_Specification_License-v1.md)), the licence also used by
Sendspin, developed through the Joint Development Foundation. It grants, free of
charge and royalty-free:

- the right to copy, adapt and **translate** the text, with attribution;
- a **patent licence from every contributor** for implementations of the
  specification, within the [Scope](Scope.md);
- a **reciprocal patent licence between implementers**, so that no implementer
  can use its own patents against another.

Anyone — including a manufacturer shipping a commercial device — may implement
OAAT. No fee, no certification cost, nobody to ask. To benefit from the patent
licences, include the [licence](Community_Specification_License-v1.md) with
your implementation (in the root of a source distribution, or in the
documentation or legal notices of a product), or add your name to
[Notices.md](Notices.md) by pull request (Section 2.1.3).

MozAIk Labs — Bertrand Clech contributes the specification as written to date
under this licence. Maintainer and Editor, in the sense of the
[Governance](Governance.md): Bertrand Clech (@renesenses). Contributions to the
specification are made under the
[Contributor License Agreement](CONTRIBUTOR-LICENSE-AGREEMENT.md); see
[Contributing.md](Contributing.md). Earlier versions (up to RFC 0.3.0) were
published under CC BY 4.0 with a royalty-free patent grant, which remains in
effect for them — see [docs/LICENSE-SPEC.md](docs/LICENSE-SPEC.md).

\*\* **The reference implementation** (`crates/`) is open source under the
[Apache License 2.0](LICENSE). Embed it, modify it, ship it inside a product you
sell — there is nothing to negotiate, no fee, and nobody to notify. Writing your
own implementation from the specification instead requires nothing either.

It was under the Business Source License until September 2026. That licence
restricted commercial use of *this code*, which no patent grant on the
specification could offset: a manufacturer weighing two protocols compares the
cost of integrating them, and rewriting the endpoint rather than importing it is
a cost. The restriction protected nothing that existed, so it went.

"OAAT", "Open Advanced Audio Transport" and the OAAT logo are trademarks of
MozAIk Labs. Neither licence grants trademark rights: see
[TRADEMARKS.md](TRADEMARKS.md) for what you may do without asking and what
needs permission. The conformance tool is `oaat-test`.

## Contributing

Contributions are welcome by pull request. They follow the
[Community Specification Contribution Policy](Contributing.md) and are made
under the [Contributor License Agreement](CONTRIBUTOR-LICENSE-AGREEMENT.md),
accepted by the act of contributing; there is no CLA bot. In addition, as a
contribution policy of this repository, every commit must carry a
[Developer Certificate of Origin](https://developercertificate.org/) sign-off
(`Signed-off-by: Your Name <you@example.com>`, added by `git commit -s`), for
the specification and the code alike. Code of Conduct: see
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md); contact in [Notices.md](Notices.md).

## Author

Bertrand Clech / MozAIk Labs
