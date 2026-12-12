# finledger server/client needs vs current endurox-rs bindings

Gap analysis for building `finledger-xatmi` (server binaries `acctsrv`,
`paysrv`, `ledgsrv` and the typed client used by `finledger-http`) on the
current bindings. Line numbers refer to branch `agent/w2` at the time of
writing. finledger contract: `specifications/UBF-CONTRACT.md` (workspace repo).

## What a finledger server binary needs and what exists

| Need | Binding support | Evidence |
| --- | --- | --- |
| `tpsvrinit(argc, argv)` with server args | `ServerHooks::new(fn(&AtmiCtx, &[String]) -> AtmiResult<()>)` | `src/atmictx_srv.rs:29`, `:74` |
| `tpsvrdone` | `ServerHooks::done(fn(&AtmiCtx))` | `src/atmictx_srv.rs:32`, `:88` |
| Per-worker `tpsvrthrinit`/`tpsvrthrdone` (DB handle per dispatch thread) | `ServerHooks::thread_init` / `::thread_done` | `src/atmictx_srv.rs:44`, `:50`, `:99`, `:110` |
| Run the dispatch loop until shutdown | `AtmiCtx::tp_run(ServerHooks)` — handles argv, installs `ATMI_SRVLIB_NOLONGJUMP`, reports the saved init error | `src/atmictx_srv.rs:1525`, `:1536` |
| Advertise a Rust service (no `extern "C"` in user code) | `AtmiCtx::tpadvertise(svc, fn(&AtmiCtx, &mut TpSvcInfo))`, callable only inside the init hook (enforced, `TPEPROTO` otherwise) | `src/atmictx_srv.rs:879`, `:884` |
| Dynamic advertise/unadvertise at runtime (admin ops) | `tpadvertise` / `tpunadvertise` work from service handlers | `src/atmictx_srv.rs:906`; test `rs_it_control`, `tests/01_server_api/src/bin/rs_it_server.rs:198` |
| Take the UBF request in the handler | `TpSvcInfo::take_data_ubf()` | `src/tpsvcinfo.rs:143` |
| Reply UBF with status + application rcode | `AtmiCtx::tpreturn_ubf(status, rcode, ubf, flags)`; ownership transfers exactly once; reply deferred until the handler returns when it still holds the request | `AtmiCtx::tpreturn` / `::tpreturn_ubf` in `src/atmictx_srv.rs`; `DispatchFrame` rationale `:317` |
| Forward to another service | `AtmiCtx::tpforward_ubf(svc, ubf, flags)` | `src/atmictx_srv.rs:1040` |
| Allocate reply UBF in the handler | `ctx.tpalloc_ubf(size)` | `src/atmictx.rs:309` |
| Concurrent handlers (maxdispatchthreads > 1) | worker context views per dispatch; `RustServiceCallback` is `fn` (no captures) — shared state must be `Send + Sync` statics | `src/atmictx_srv.rs:124`, `:398` |
| Poller/periodic/before-poll extensions | full API, main-thread only (enforced) | `src/atmictx_srv.rs:1180`, `:1282`, `:1360` |

Conclusion: the lifecycle/dispatch skeleton finledger needs **exists** and is
battle-tested by `tests/01_server_api` (RPC, forward, embedded UBF, worker
lifecycle, OAPI/ctx-send variants).

## What the typed client needs and what exists

| Need | Binding support | Evidence |
| --- | --- | --- |
| Allocate UBF, set fields from a typed struct | `ctx.tpalloc_ubf` + `TypedUbf::ubf_write(&struct, realloc)` with `#[derive(UbfSerialize)]` | `src/typed_ubf.rs` (via `src/ubf_serde.rs:154`) |
| `tpcall` UBF request → UBF reply | `AtmiCtx::tpcall(svc, &req, &mut rsp, flags)` (reply UBF enforces `TPNOCHANGE`) and `tpcall_inplace(svc, &mut buf, flags)` | `src/atmictx_xatmi.rs:68`, `:96` |
| Read reply fields into a typed struct | `TypedUbf::ubf_read::<T>()` with `#[derive(UbfDeserialize)]` | `src/ubf_serde.rs:159` |
| Get `RESULT_CODE`/`ERR_MSG` even when `tpcall` returned `TPESVCFAIL` | reply pointer/length are adopted before the error returns | `src/atmictx_xatmi.rs:157-168` |
| Server rcode from `tpreturn(rval=TPFAIL, rcode)` | **missing** — native `tpurcode` is not bound; the finledger convention stores `RESULT_CODE` in the UBF so this is an alternative, not a blocker | this gap is implemented in this branch |

## Gaps found (with severity)

### G1 — handler returning without replying sends an empty failure reply (fixed)

Every sample handler starts with
`let mut ubf = match svc.take_data_ubf() { Some(b) => b, None => return }`
(e.g. `tests/01_server_api/src/bin/rs_it_server.rs:22-26`). The `None`/early
`return` path sends **no** reply from Rust: the dispatch trampoline only fails
the call for panics or missing handlers
(`src/atmictx_srv.rs:453`: `!frame.replied && (panicked || cb.is_none())`).
A handler that returns without replying leaves it to native code
(`libatmisrv/svqdispatch.c`, "No return from service!"), which replies
`TPFAIL`/`TPESVCERR` with an **empty buffer** — the client loses the request
content it could otherwise inspect, and the server log gets a warning per
occurrence. For finledger every `ACCT_*`/`PAY_*` service would hit this on a
malformed (non-UBF) request.

Fix: the trampoline now auto-replies `TPFAIL` with the still-owned request
when a handler returns without any reply (skipped when the request carried
`TPNOREPLY`, and `tpcontinue()` marks the frame as handled). Related:
`TpSvcInfo::take_data_ubf` used to *consume and drop* the request when it was
not UBF, destroying the evidence; it now restores the buffer so the failure
reply echoes the original request.

### G2 — `tpurcode` unreachable from Rust clients (fixed)

C clients read the `rcode` argument of a server's `tpreturn(TPFAIL, rcode, ..)`
via `tpurcode()` (`xatmi.h:94`, thread/context-local `M_svc_return_code`, set
at `libatmi/tpcall.c:987` when a failed reply arrives). The bindings never
exposed it, so a finledger client could not retrieve a service's application
return code except by parsing UBF fields. Added `AtmiCtx::tpurcode()`.
The finledger UBF contract carries `RESULT_CODE` in the reply buffer, so this
is a convenience path (and the natural carrier when the reply buffer could not
be adopted).

### G3 — no closure captures in service handlers (accepted, do not fix)

`RustServiceCallback` is a plain `fn` pointer (`src/atmictx_srv.rs:124`);
handlers cannot capture a DB pool directly. finledger will hold per-server
resources in `OnceLock` statics (per-thread DB handles in the
`thread_init` hook). This matches the zero-allocation callback design and the
existing test-suite style; widening to `Box<dyn Fn>` was deliberately not done.

### G4 — typed wrappers live in finledger-api, not the bindings (recommended split)

`UbfSerialize`/`UbfDeserialize` derives already give typed request/reply
structs (`examples/complex_ubf.rs`), and `ubf_write`/`ubf_read` compose with
`tpcall_inplace`. A binding-level "typed service call" facade (allocate →
write → call → read → map `RESULT_CODE`) would hard-code one error convention;
it belongs in `finledger-xatmi::client` (W7) or `finledger-api` (W4) on top of
these primitives. Documented here so nobody re-proposes it at the binding layer.

### G5 — hand-written UBF field ids need the type bits (fixed)

A UBF field id packs the field type into its high bits
(`(type << 25) | number`, native `EFFECTIVE_BITS`, `include/ubf_int.h:83`);
`mkfldhdr` bakes this into generated constants, but a hand-written table in
Rust fails at runtime with `BBADFLD` unless the encoding is applied. The new
`ubf_fid!(STRING, 1100)` macro (see `README.md`, mapping section) provides the
canonical encoding. `finledger-api/src/fields.rs` currently carries a private
`fldid()` const fn for the same purpose; it can switch to `ubf_fid!` or keep
its local helper — both produce the same values.

### G6 — minor ergonomics observed, no action taken
- `TpSvcInfo::len()` is the *framework-reported* length; UBF replies often
  report 0 (`tpsvcinfo.rs:74-82` documents this). finledger must never use it
  for payload decisions — use field access instead.
- `tpreturn` rcode is `i64` and delivered verbatim; finledger error codes
  (100/101/102/103/104/199/500 from `UBF-CONTRACT.md`) fit directly.
- String fields are recommended for all payload fields in v1 (contract note);
  `bchg(field, occ, UbfValue::String(..), realloc=true)` and
  `bget_string(field, occ)` cover them.

## API sketch for finledger-xatmi (W7)

```rust
use endurox_rs::{AtmiCtx, AtmiResult, ServerHooks, TpReturnStatus, TpSvcInfo, TypedUbf, UbfValue};

fn server_init(ctx: &AtmiCtx, _args: &[String]) -> AtmiResult<()> {
    ctx.tpadvertise("ACCT_OPEN", acct_open)?;
    ctx.tpadvertise("ACCT_GET", acct_get)?;
    Ok(())
}

fn acct_open(ctx: &AtmiCtx, svc: &mut TpSvcInfo<'_>) {
    let mut req = match svc.take_data_ubf() {
        Some(u) => u,
        None => return, // dispatch auto-replies TPFAIL echoing the request
    };
    match handle(&req) {
        Ok(reply) | Err(reply) => {
            let status = if reply_ok(&reply) { TpReturnStatus::Success } else { TpReturnStatus::Fail };
            ctx.tpreturn_ubf(status, 0, req, 0); // RESULT_CODE field carries 0/100/...
        }
    }
}

fn main() {
    let ctx = AtmiCtx::new().expect("ctx");
    ctx.tp_run(ServerHooks::new(server_init)).expect("server run");
}
```

Client side (finledger-http/W6 via finledger-xatmi::client):

```rust
let mut buf = ctx.tpalloc_ubf(1024)?;
buf.ubf_write(&open_req, true)?;                    // typed struct from finledger-api
ctx.tpcall_inplace("ACCT_OPEN", &mut buf, 0)?;      // on TPESVCFAIL the buffer still
let reply: AcctOpenReply = buf.ubf_read()?;         // holds RESULT_CODE/ERR_MSG/CORR_ID
```
