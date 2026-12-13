# Changelog

The crate version is a monotonically increasing patch number; notable
changes are summarized here, newest first. Breaking changes during the
development phase are expected and called out.

## [0.1.350] — 2026-12-13 (it2)

- `01_server_api`: new `panic` scenario — a service that panics with the
  request still owned fails the call with TPESVCFAIL and returns the request;
  one that panics after taking the request returns a fresh empty buffer
  (no double free, no leaked edits); three rounds of each leave dispatch
  healthy; a CARRAY echo (embedded NUL/high bytes) round-trips afterwards.
- **Breaking:** `AtmiCtx::tppost` takes the payload as
  `Option<&TypedBuffer>`; `None` posts the event without a buffer, matching
  native `tppost(eventname, NULL, 0, flags)` for payload-free domain events.
- `tests/ubf_fields` fixture: fixed the field-id extraction so constants no
  longer collapse to `32` when `mkfldhdr` emits `((BFLDID32)<id>)` casts —
  on affected installs every IT scenario ran degenerately (string reads
  returned `"0"`).
- The v9 scripting, DLM and Saga API surfaces compile only where the native
  install provides them (`build.rs` probes; cargo features are advisory);
  the stock 8.0.10-2 image builds and its IT scenarios execute against it.
- Scripting examples: per-item probe gating with skip-note fallback mains,
  so example targets build on stock installs.
- `01_server_api`: new stock-runnable `events` scenario (subscribe, payload
  and payload-free posts, delivery counts); DLM-only flows gated behind the
  advisory `dlm` feature (default features are now empty).
- Docs: `docs/it-runtime-validation.md` (live-domain IT runbook with the
  first execution record), `docs/gateway-build.md` (gateway feature matrix,
  `ctx-send` obligations, export flow), `README` events example.
