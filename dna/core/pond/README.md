# dna/core/pond — pinned copies of pond libraries

Copied from hale-lang/pond, verbatim but for what is named below. The toolchain embeds these files
with the core and vendors them beside it (`vendor/dna/pond`), so a
governed project needs no network and no `hale fetch` to reach its
memory or its nerves.

- `db/`, `pq/`: `pond/db` and `pond/pq` at `9566cb8` (2026-12-06), their
  source files only (not their tests or examples). The core opens memory
  through `db::DbDriver` and `pq::PgConn` (GH #985), over TLS with the
  habitat's CA as `tls_options.ca_file` (a DSN's `sslrootcert`, which the
  core reads) and, when asked, SCRAM-SHA-256-PLUS (`channel_binding`).
  Changes of this repository's that pond does not have yet:
  - transactions on a pooled connection (GH #1792): `PgPool.transaction(body)`
    and `PgConn.transaction(body)` over the `Transaction` interface
    (`pool.hl`), which BEGIN, run the body's `apply(tx)` on one held
    connection, and COMMIT or ROLLBACK before the connection is released;
    a body is refused on a connection already in a transaction;
  - `PgConn.vault`: the password presented from a `std::secret` vault
    entry, revealed into the SCRAM exchange alone (GH #989);
  - `connect_timeout_ms` on `PgConn` and `PgPool` (10 s): the dial is
    `connect_within` it, and one that runs out is `connect_timeout`;
    that and a refused connect (`connection_refused`, GH #1030) are
    fail-fast, so `open()` does not redial them;
  - a DataRow is appended to one buffer rather than concatenated into
    the result text (n rows no longer cost O(n²) bytes);
  - the `prefer` plaintext notice goes to stderr, not stdout (GH #1590);
  - `@bounded_by` in place of `@unbounded` where the bound is named,
    and no `@unbounded` on `wire.hl`'s `sasl_mechanisms`.
- `realtime/nats/`: `pond/realtime/nats` at `9566cb8` (2026-12-06), its
  source files only (not its tests or examples). The nerves (GH #986):
  the node's host and the organization bind their topics to its
  `NatsAdapter`, and a pinned `NatsConn` carries them over NATS
  JetStream. Pond now has what this copy used to add — `NatsConn`'s
  `untyped` prefix (GH #987), `NatsPublisher` (GH #986), the sealed
  `credential` on `NatsClient`, `NatsConn` and `NatsPublisher` (GH #989),
  a reply inbox prefix and a dial bounded by the client's `timeout` — in
  its own form, and this copy takes pond's. Changes of this repository's
  that pond does not have yet:
  - a URL's `?ca=<path>` (`tls://127.0.0.1:18123?ca=<habitat>/tls/ca.pem`,
    as the habitat hands its nerves' URL) names the CA the server is
    verified against when `tls_options.ca_file` names none, and the
    query is not read as part of the host and port (`client.hl`
    `parse_url`, `url_param`);
  - the TLS handle `open_as` gets from `upgrade_with` is typed `Int`, so
    the allocation summary reads the program alone as it reads it
    whole (`alloc_summary_own_rows`);
  - `NatsConn` names a nerves role's bare user (`spine`, `head`, …) for
    the organization's account when `HALE_DNA_NATS_ORG` is set
    (`adapter.hl` `account_user`, by the rule of `dna::nerves_user`);
  - `NatsPublisher` says a message it could not deliver on stderr, not on
    `std::log`: a program that logs withdraws its artifact's exactness,
    and a fleet claim over a program bound to the publisher (the trio's
    worker, `orders_pass_the_api`) could no longer be certified;
  - `NatsConn`, its durable made again after a refused pull, pulls next
    at the refused pull's deadline, not at once: the owner reads
    `pull_refused` between its own steps (the host's `pulse_stopped`),
    and a pull answered at once ended the outage before it looked
    (`adapter.hl` `on_created`);
  - `@bounded_by` in place of `@unbounded` where the bound is named,
    and no `@unbounded` where it silences nothing (`client.hl`,
    `adapter.hl`, `fake.hl`, `log.hl`, `proto.hl`);
  - a blocking pull with no expiry (`JsPuller.fetch(c, n, 0, false)`) has
    no local deadline: the server holds it until messages come, so
    `wants_pull` does not ask for another after 2 s and an idle consumer
    keeps one outstanding request, not one more every 2 s
    (`pull.hl` `pull_deadline_ns`).

A refresh keeps these until pond has them: copy the directories' source
files from pond again, carry the changes above onto them, update the
commits here and `POND_FILES` in `crates/hale-dna/src/lib.rs` for a file
added or gone. `hale check dna/core/pond/pq` and
`hale check dna/core/pond/realtime/nats` must stay clean.
