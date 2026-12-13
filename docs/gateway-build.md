# Building a gateway against the bindings — the finledger httpd case

How a long-lived, thread-crossing XATMI client consumes this crate: which
endurox-rs features the path really needs and why, the obligations an author
must keep under `ctx-send`, the Plan-B export/build flow for gateway-mode
binaries, and the failure modes already seen in practice. Audience: gateway
authors and anyone extending the pattern. The reference implementation is
`finledger-http`'s `XatmiGateway`
(`external-repo/rust-demo-project/crates/finledger-http/src/gateway_xatmi.rs`)
over `finledger-xatmi`'s typed client; it passed a full bindings-usage audit
(ownership, Send discipline, flags, error mapping) — cite it, do not improvise
a second pattern.

## 1. Feature matrix — what the gateway path actually induces

The switch is `finledger-http`'s `xatmi-gateway` feature:

```toml
xatmi-gateway = ["dep:finledger-xatmi", "dep:endurox-rs", "endurox-rs/ctx-send"]
```

`finledger-xatmi` depends on `endurox-rs` with no features, so the induced
endurox-rs feature set of a gateway build is **exactly `{ctx-send}`**.

| Feature | Induced today | Why it exists in the bindings |
| --- | --- | --- |
| `ctx-send` | **yes** | Default `AtmiCtx` is `!Send`: it wraps the thread's native TLS session, so it cannot move into a multi-threaded server. `ctx-send` swaps the context to the native Object API (`O*` entry points), making `AtmiCtx` `Send + !Sync` — movable, still not shareable without a lock. That is the whole contract the gateway needs. |
| `tokio` | no | Optional async reply demux: `into_tokio()` wraps the context in a `TokioAtmiCtx` adapter that waits on the native pollable reply fd (EPOLL backend on the stock image) instead of blocking. Nothing in `finledger-http`/`finledger-xatmi` references it (grep-verified 2026-12-13): the gateway issues synchronous `tpcall`s. |
| `async-io` | no | The runtime-neutral twin of the tokio driver (same demux, `async-io` reactor). Same status. |

Two consequences:

- **Why the bindings gate still runs the superset** (`--features
  ctx-send,tokio,async-io`): cargo feature unification means *any* crate
  entering the graph can widen the set for every other crate in the same
  build. Keeping the superset compiling catches that class before an e2e
  export does.
- **Do not "prepare" by enabling `tokio`/`async-io` on the gateway** without
  using the adapters: they add dependencies and widen the tested surface for
  nothing. Reach for them only when a gateway actually awaits replies inside
  an async runtime — then the adapters own the blocking, the Mutex pattern
  changes (one context per worker; see the `AsyncAtmiCtx` README section), and
  the audit obligations in §2 must be re-derived for that shape.

## 2. ctx-send obligations for a gateway author

`Send + !Sync` means: the context may move between threads, but all use must
be serialized. The audited pattern, obligation by obligation:

1. **Serialize all context use behind one lock.** `XatmiGateway` holds
   `Mutex<FinLedgerClient>` and the client owns the `AtmiCtx`
   (`gateway_xatmi.rs:45`); every call site takes the lock
   (`gateway_xatmi.rs:122-124` and siblings). This is not only a data race
   guard: the context carries one-shot per-call state (see 3) and a native
   session that must not interleave.
2. **No `!Send` leaks through the gateway boundary.** The gateway holds no
   `Rc`/`RefCell`/raw context borrows; buffers are created inside a call and
   consumed or dropped before the lock is released (a `TypedBuffer<'ctx>`
   cannot outlive the context borrow — the lifetime enforces it). The compile
   gate for the whole property is one line: `fn assert_send_sync<T: Send +
   Sync>() {}` applied to the gateway type (`gateway_xatmi.rs:321`).
3. **One-shot timeout scoping.** Per-call block timeouts are set with
   `tpsblktime(secs, TPBLK_NEXT)` immediately before the call, inside the
   same serialized section (`client.rs:294-304` → `client.rs:190,260`). With
   serialized use the "next call" is always the call you just configured;
   concurrent unlocked use would let one request's timeout land on another's
   call.
4. **Poison tolerance.** Every lock site uses
   `unwrap_or_else(|poisoned| poisoned.into_inner())` so a panic inside one
   request does not permanently wedge the gateway (`gateway_xatmi.rs:67,123`
   and siblings).
5. **Servers stay on default features.** `acctsrv`/`paysrv`/`ledgsrv` use the
   plain thread-bound `AtmiCtx` with `tp_run` — do not flip the whole
   workspace to `ctx-send` just to build the gateway; that changes the server
   binaries too (unification), and the export flow in §3 is staged for
   exactly that reason.

Error-envelope contract worth copying: only `TPESVCFAIL` is treated as "a
typed error reply landed in the buffer" (`client.rs:197,267` — parse the
envelope); every other `tpcall` error is transport and maps to its own
result class (see the W7 finding on `TPENOENT`/`TPETIME` → INTERNAL
classification, routed 2026-12-13).

## 3. Export/build flow for gateway-mode binaries (Plan B)

Compilation always happens in Modal (`modal/rust.py` mounts *your* worktree
pair: `rust-demo-project/` + sibling `endurox-rs/`; `finledger-xatmi`'s path
dependency `../../../endurox-rs` resolves inside that mount). Master's
`export_bins` is two-stage so the unification stays contained:

```bash
cd <your-worktree>/rust-demo-project
/home/doz/dozenv/bin/modal run modal/rust.py::export_bins --tag planb-$(date +%H%M) \
    --tap --gateway          # TAP PHY for OS-reachable loopback-free e2e; gateway
                             # = production XatmiGateway httpd
# fetch (httpd in the artifact dir is the gateway build; servers are stub-mode)
/home/doz/dozenv/bin/modal volume get finledger-e2e-out artifacts/planb-XXXX/ target/release/
```

`gateway=True` rebuilds **only** `finledger-httpd` with
`--features finledger-http/xatmi-gateway` after the plain workspace build
(`modal/rust.py::_export_bins`); enabling the gateway for the whole workspace
would switch `endurox-rs/ctx-send` on for the server binaries too — binaries
nobody has booted in that mode. The exported httpd joins the domain at launch
(`XatmiGateway::connect(30)` in `finledger-http/src/main.rs`), so it needs the
env of a booted domain (`conf/settest1`; see `docs/it-runtime-validation.md`
for the local-domain procedure and its mqueue-headroom prerequisites).

The single-flight rule applies: one `modal run` at a time.

## 4. Troubleshooting — the failures already seen

| Symptom | Cause | Fix |
| --- | --- | --- |
| `error[E0308] ... expected \`*mut i8\`, found \`*const i8\`` × 6 at `Otpalloc`/`Otplogex`/`Ondrxlogex`/`Oubflogex`/`Otplogsetreqfile_direct` when the gateway feature is on | **Stale bindings worktree**: the sibling `endurox-rs` checkout predates the ctx-send const-cast merge (9197202). Reproduced verbatim on 66f5a37; the same feature set is clean on current main (Modal `ap-MOjNr1gOp3yzsDWRFJ20GO`). Bindings-side symptom, workspace-side cause. | Update the sibling `endurox-rs` worktree to current main (`git -C ../endurox-rs log --oneline -1` to check) and re-export. |
| Gateway build compiles for one agent, fails for another, no code changed | **Feature-set drift via unification**: a crate enabled elsewhere (or a stale `Cargo.lock` in one worktree) widens/narrows the endurox-rs feature union. | Compare `cargo tree -e features -p finledger-http` (in-container via `cmd`) between the failing and passing worktrees; keep the induced set minimal (`ctx-send` only) and let the bindings gate own the superset. |
| `xadmin start` fails `ERROR ! Queue error` / logs show `Too many open files` on a queue open | System mqueue budget exhausted (`fs.mqueue.max_queues` is 8 on the dev box; a foreign domain may occupy the slots). | `docs/it-runtime-validation.md` §1.2: check occupancy, never stop another lane's domain — wait or ask. |
| `xadmin provision`/`start`: `Missing config key NDRX_RNDK` | Stale `conf/app.ini` from a previous provision. | Remove `conf/app.ini` + `conf/settest1` and re-provision (runbook §3). |
| httpd fails at `XatmiGateway connect` (tpinit/`AtmiCtx::new` error) | Domain not booted, or the httpd was launched without the domain env. | Boot the domain first and source `conf/settest1` before launching the exported httpd. |
| `error[E0601]: \`main\` function not found in crate \`scripting_*\`` during any build of examples/tests | An example target whose `main` was stripped by a build probe (fixed for the v9 scripting examples by skip-note mains, commit dcdc6b8). | Should not recur; if a new example shows it, it needs the same fallback-main treatment — route to the bindings owner. |
