# IT runtime validation via Plan B (events IT and friends)

Procedure for executing the endurox-rs integration-suite scenarios that need a
**live Enduro/X domain** on the dev box. In-container (Modal) domain boots are
blocked by the platform's missing `fs.mqueue` sysctls (`modal/README.md` "Known
limitations"), so the pattern is: **build in Modal, execute locally** (Plan B,
`modal/PLAN-B.md`). Written for the standing events-IT validation
(`01_server_api` `events` + `reply-types`, exercising `tppost`'s
`Option<&TypedBuffer>` payload and the reply-type contracts); the same steps
work for any scenario of a `tests/NN_*` suite with a `run.sh`.

Status: **pending two unblocks** (tracked by the orchestrator):

1. mqueue headroom on the dev box — `/proc/sys/fs/mqueue/max_queues` is 8 and
   a foreign finledger domain may occupy those slots (see §1.2).
2. `export_it_bins` not yet in `modal/rust.py` (§2) — W1 owns that file; the
   temporary worktree-local export below is the accepted interim path.

When relayed "unblocked", §3 → §5 execute top to bottom with no
re-derivation.

## 1. Prerequisites

### 1.1 Toolchain facts (verified on this box, 2026-12-13)

- Local Enduro/X 8.0.10 install: `/usr/bin/xadmin`, `/usr/lib/libatmi.so`,
  `/usr/include/atmi.h` (same deb major as the Modal image).
- Binaries built in the Modal image (Ubuntu 22.04, glibc 2.35) run on this
  box's newer glibc (2.41) — forward-compatible, this is the Plan-B premise.
- **Never run cargo/rustc locally.** All compilation happens in Modal; locally
  we only provision a domain, copy binaries, and run them.

### 1.2 mqueue headroom and foreign-domain safety

Enduro/X opens several POSIX mqueues per process. Two hard limits:

- `/proc/sys/fs/mqueue/max_queues` — system-wide queue count (currently **8**).
- `/proc/sys/fs/mqueue/msgsize_max` — per-message size (currently 1049600;
  the suite provisions `msgsizemax=40000`, fine).

Check occupancy **before** starting:

```bash
cat /proc/sys/fs/mqueue/max_queues
ls /dev/mqueue | wc -l          # queues currently open system-wide
ls /dev/mqueue | head           # prefix shows the owning domain (e.g. finledger,*)
pgrep -af ndrxd                 # each ndrxd prints its own -k <rndk> key
```

Rules:

- **Never stop another lane's domain.** A running `ndrxd -k finledger-rndk-*`
  belongs to another workstream; do not `xadmin stop` it, do not kill it, do
  not `ipcrm` its resources. Wait for it to exit, or ask the orchestrator to
  have its owner tear it down.
- If `ls /dev/mqueue | wc -l` plus the ~10 queues this suite needs would
  exceed `max_queues`, the boot **will** fail (next bullet) — wait or ask;
  do not work around it by touching the foreign domain.
- Root may raise the limit one-time: `sysctl -w fs.mqueue.max_queues=256`
  (persist per site policy). Ask, do not assume.

### 1.3 Failure signature to recognize

`xadmin start -y` failing with

```
ERROR ! Queue error, check logs
```

and `log/xadmin.log` / `log/ULOG.*` containing

```
Failed to open queue: [/test1,sys,bg,xadmin,<pid>] - ... err: Too many open files
```

means `mq_open` returned `EMFILE`: the system-wide queue budget is exhausted
(§1.2). This is an environment condition, **not** a bindings failure. A stale
`Missing config key NDRX_RNDK` instead means leftover `conf/app.ini` — §3's
cleanup step handles it.

## 2. Build step (Modal) — pending W1 adoption

The harness has no entrypoint for suite-crate binaries (`export_bins` stashes
only finledger workspace bins). Two acceptable paths:

- **Preferred (once adopted)**: W1 merges a permanent `export_it_bins`
  entrypoint into `modal/rust.py`.
- **Interim (accepted)**: add the same function to the *worktree-local*
  `modal/rust.py` of the worktree whose `endurox-rs` you are validating. It
  is uncommitted local tooling in W1's repo — revert after fetching the
  binaries. Add next to `export_bins`:

```python
@app.function(
    image=image,
    volumes={CARGO_HOME_VOL: cargo_home, "/finledger-e2e-out": e2e_out},
    cpu=2, memory=4 * 1024, timeout=3600,
)
def _export_it_bins(tag: str, suite: str) -> str:
    env = os.environ.copy(); env["CARGO_HOME"] = CARGO_HOME_VOL
    dst = f"/finledger-e2e-out/artifacts/{tag}"; os.makedirs(dst, exist_ok=True)
    argv = ["cargo", "build", "--manifest-path",
            f"{WS_EDRS}/tests/{suite}/Cargo.toml",
            "--target-dir", CARGO_TARGET_DIR]
    proc = subprocess.run(argv, cwd=f"{WS_EDRS}/tests/{suite}", env=env)
    if proc.returncode != 0:
        return f"BUILD FAILED rc={proc.returncode}"
    stashed = []
    for b in ("rs_it_server", "rs_it_client"):
        src = f"{CARGO_TARGET_DIR}/debug/{b}"
        if os.path.isfile(src):
            shutil.copy(src, os.path.join(dst, b))
            os.chmod(os.path.join(dst, b), 0o755); stashed.append(b)
    return (f"stashed to Volume finledger-e2e-out artifacts/{tag}: "
            f"{', '.join(stashed) or 'none'}")

@app.local_entrypoint()
def export_it_bins(tag: str = "", suite: str = "01_server_api"):
    if not tag:
        tag = time.strftime("itbins-%Y%m%dT%H%M%SZ", time.gmtime())
    msg = _export_it_bins.remote(tag, suite)
    print(msg)
    if msg.startswith("BUILD FAILED"):
        sys.exit(101)
```

Run from the **rust-demo-project checkout of your worktree** (the mount is
the worktree two levels above `modal/rust.py`, so it builds *your* endurox-rs
checkout — record its commit first):

```bash
cd /home/doz/wb-workdir/tx-doz-dev/worktrees/agent-02/endurox-rs && git rev-parse HEAD
cd /home/doz/wb-workdir/tx-doz-dev/worktrees/agent-02/rust-demo-project
/home/doz/dozenv/bin/modal run modal/rust.py::export_it_bins --tag it-$(date +%H%M) > /tmp/it-export.log 2>&1
echo "exit=$?"; tail -3 /tmp/it-export.log     # expect: "stashed ...: rs_it_server, rs_it_client"
mkdir -p /tmp/itbins
/home/doz/dozenv/bin/modal volume get finledger-e2e-out artifacts/it-XXXX/ /tmp/itbins/
```

Keep one `modal run` at a time (single-flight). A `BUILD FAILED rc=101` here
is a real compile failure of the suite crate — fix before proceeding.

## 3. Domain boot (local, Plan B)

All commands in one shell; `settest1` exports `NDRX_APPHOME`/`NDRX_CCONFIG`
for everything after it. Mirrors `tests/01_server_api/run.sh` minus the
`cargo build` (binaries come from §2):

```bash
SUITE=/home/doz/wb-workdir/tx-doz-dev/worktrees/agent-02/endurox-rs/tests/01_server_api
cd "$SUITE" || exit 1
mkdir -p log bin ubftab
cp /tmp/itbins/it-XXXX/rs_it_server bin/rs_it_server
cp /tmp/itbins/it-XXXX/rs_it_client bin/rs_it_client
chmod +x bin/rs_it_server bin/rs_it_client
cp ../../tests/ubftab/test.fd ubftab/test.fd
rm -f conf/app.ini conf/settest1          # provision regenerates both
find log -type f -exec rm -f {} +
xadmin stop -c -y >/dev/null 2>&1         # only touches THIS domain (key 44000)
xadmin provision -d -vaddubf=test.fd -vtimeout=60 -vmsgmax=10 -vmsgsizemax=40000 \
  || { echo PROVISION_FAILED; exit 1; }
. conf/settest1
export LD_LIBRARY_PATH=/usr/lib
export PATH="$SUITE/bin:$PATH"
xadmin start -y || { echo START_FAILED; exit 1; }
sleep 2
```

Provision success prints `Provision succeed!`; `xadmin start -y` must reach
`Boot completed`/no ERROR before the scenarios. Any failure: see §1.3.

## 4. Scenarios

Client exit code 0 with **no output** (plus the noted printlns) = pass; the
asserts are silent. On failure the client prints the failed expectation and
exits 1 — pair with `log/rs_it_server.log` and `log/ULOG.*`.

### 4.1 `tpcall` — sanity that the domain, advertise and echo path work

```bash
bin/rs_it_client tpcall; echo "tpcall=$?"
```

Expected: `tpcall=0`, no output. (Asserts echo round-trip
`RS_IT_ECHO` → `RUST-SERVER:HELLO`.)

### 4.2 `events` — the standing validation (tppost payloads, event bus)

```bash
bin/rs_it_client events; echo "events=$?"
```

Expected: `events=0`, no output. What each assert proves, in order
(`run_events` + `wait_event_count` in `rs_it_client.rs`):

| Step | Assert | Meaning |
| --- | --- | --- |
| `tpcall RS_IT_SUBSCRIBE` | (service subscribes `^RS_API_EVENT$` → `RS_IT_EVENT`, returns handle) | server-side `tpsubscribe` + `TpEvCtl` |
| `tppost("RS_API_EVENT", Some(&request), 0)` | `== 1` | broker counted exactly one consumer |
| poll `RS_IT_EVENTCOUNT` | reaches `1` within 5 s | payload event actually delivered |
| `tppost("RS_API_EVENT", None, 0)` | `== 1` | **payload-free post** (native NULL data) accepted and counted |
| poll `RS_IT_EVENTCOUNT` | reaches `2` within 5 s | NULL-payload event delivered; handler returned without replying and the dispatch fallback satisfied the broker |
| `tpunsubscribe(subscription, 0)` | `== 1` | exactly one subscription removed |
| `tppost(..., Some(&request), 0)` | `== 0` | no subscribers → zero consumed, no error |
| `tppost(..., None, 0)` | `== 0` | same for the None path |

A hang at a `wait_event_count` poll prints `event was not delivered` after
5 s — check `log/rs_it_server.log` for `rs_it_event` activity and `xadmin psc`
for `tpevsrv`/`RS_IT_*` availability.

### 4.3 `reply-types` — reply type/negotiation contracts

```bash
bin/rs_it_client reply-types; echo "reply-types=$?"
```

Expected on stock installs: `reply-types=0` plus exactly one line
`skipping DLM-driven reply-type checks: rebuild with --features dlm` (the
DLM-driven block is feature-gated; see below). Proven contracts, in order:

- UBF service replying CARRAY → `TPEOTYPE`, caller's output buffer untouched
  (`KEEP` intact).
- Same via `tpacall`/`tpgetrply` → `TPEOTYPE`.
- Generic (`into_inner`) reply path succeeds; payload type reports `CARRAY`;
  bytes equal the request; `TypedUbf::from_typed` rejects it afterwards.
- `RS_IT_BAD_FORWARD` failure path → `TPESVCFAIL`.
- (DLM-driven repeats of the same checks only run where the `dlm` feature and
  a DLM-capable native are both present — not on stock.)

### 4.4 Optional extras while the domain is up

`tpforward`, `inner-ubf`, `inplace`, `no-reply`, `reply-new`,
`tpacall-getany`, `dynamic-advertise` follow the same shape
(`bin/rs_it_client <scenario>`; exit 0 = pass). `api-additions` needs
`--features dlm` at build time (§2 command gains
`--features dlm`) **and** a DLM-capable native — never on stock.

## 5. Teardown and verification

```bash
cd "$SUITE"
xadmin psc                                  # quick look before stop (optional)
xadmin stop -c -y
# Residue checks — all should be empty/zero:
pgrep -af rs_it_server                      # no suite server processes
ipcs -m | grep -i ace0                      # no SysV segments for key 44000
ipcs -s | grep -i ace0                      # no SysV semaphores for key 44000
ls /dev/mqueue | grep test1 | wc -l         # 0 queues left for this domain
```

`xadmin stop -c -y` only affects the domain provisioned under this suite's
`NDRX_APPHOME`/key 44000 — it cannot reach a foreign domain (§1.2). If a
`rs_it_server` survives the stop, `kill <pid>` it (it is ours), then re-check
the queue count.

## 6. Evidence to record

A completed validation reports: the endurox-rs commit the binaries were built
from (§2 first command), the `it-XXXX` artifact tag, per-scenario exit codes
(§4), the teardown checks (§5), and the Modal run id of the export build. The
compile-side gate stays `check --all-targets` in both feature sets
(default; `ctx-send,tokio,async-io`) — runtime validation complements, never
replaces, the gate.
