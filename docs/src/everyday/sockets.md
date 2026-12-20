# UDP & TLS

Below [`std::http`](./http.md), Hale provides low-level socket primitives in `std::io::udp`, `std::io::tls`, `std::io::tcp`, and `std::io::sockopt`. These modules wrap platform file descriptors (`Int`) and integrate with `where async_io` coroutine pools for non-blocking I/O.

```hale
locus Ingest {
    params {
        r: std::io::udp::Reader =
            std::io::udp::Reader { addr: "127.0.0.1", port: 9000, cap: 2048 };
    }
    run() {
        while true {
            let dg = self.r.next() or raise;   // parks until a datagram arrives, zero-alloc
            println(len(dg));
        }
    }
}

fn main() { }
```

> [!NOTE]
> For TCP servers (`std::io::tcp::Listener`, `Acceptor`, `Connections`, `Stream`) and Unix domain socket listeners (`std::io::tcp::Acceptor { path: "/run/app.sock" }`), see [HTTP § Concurrent Serving](./http.md#2-concurrent-serving).

---

## Socket & Transport Summary

| Module / Type | Primary Functions & Loci | Purpose |
|---|---|---|
| `std::io::udp` | `bind`, `send`, `recv_with_source`, `last_source_host`, `last_source_port`, `close`, `set_recv_timeout`, `join_group`, `set_multicast_ttl`, `set_multicast_loop` | Connectionless UDP datagram sockets and multicast |
| `std::io::udp::Reader` | `Reader { addr, port, cap }`, `next()` | Event-driven, zero-allocation UDP datagram reader |
| `std::io::tls` | `connect`, `connect_within`, `connect_with`, `connect_within_with`, `upgrade_with`, `Options`, `peer_cert_sha256`, `alpn_selected`, `send_bytes`, `recv_bytes`, `recv_into`, `set_recv_timeout`, `close` | Client-side TLS connections (OpenSSL with SNI and the system trust store; TLS 1.3 by default with `Options`), post-quantum key exchange where OpenSSL has it |
| `std::io::tcp` | `connect`, `connect_within`, `connect_wait`, `set_nodelay`, `set_recv_timeout`, `set_send_timeout`, `set_rx_timestamps`, `stop`, `Listener`, `Acceptor`, `Connections`, `Stream` | Outbound TCP dialing with deadlines/retries, socket tuning, and TCP/Unix listeners |
| `std::io::sockopt` | `SOL_SOCKET()`, `SO_REUSEADDR()`, etc. | Platform-independent socket option constants for `set_option_int` / `set_option_bool` / `get_option_int` |
| `std::net` | `resolve` | Every address a host name resolves to (experimental) |

---

## UDP Datagrams (`std::io::udp`)

### Binding, Sending, and Receiving

`bind` and UDP I/O calls are `fallible(IoError)` and operate on an integer file descriptor (`fd`):

```hale,fragment
let fd = std::io::udp::bind("0.0.0.0", 9000) or raise;
std::io::udp::send(fd, "127.0.0.1", 9001, "ping") or raise;
```

To receive a datagram and inspect the sender's address, call `recv_with_source` followed immediately by the thread-local accessors `last_source_host()` and `last_source_port()`:

```hale,fragment
let msg  = std::io::udp::recv_with_source(fd, 1500) or raise;  // Bytes
let host = std::io::udp::last_source_host();
let port = std::io::udp::last_source_port();
println(host, ":", to_string(port), " sent ",
        to_string(len(msg)), " bytes");
std::io::udp::close(fd);
```

- **Datagram boundaries**: Every `send` corresponds to a single `recv`. Delivery is best-effort.
- **Receive timeouts**: Call `std::io::udp::set_recv_timeout(fd, 100ms) or raise` to bound blocking receives.
- **Multicast**: Join a multicast group with `join_group` and configure multicast behavior with `set_multicast_ttl` and `set_multicast_loop`.

### Zero-Allocation Ingest (`std::io::udp::Reader`)

For high-rate UDP ingestion without per-message heap allocation, use `std::io::udp::Reader`:

```hale
locus Ingest {
    params {
        r: std::io::udp::Reader =
            std::io::udp::Reader { addr: "127.0.0.1", port: 9000, cap: 2048 };
    }
    run() {
        while true {
            let dg = self.r.next() or raise;   // parks until a datagram, zero-alloc
            // parse `dg` — a zero-copy view of this datagram's bytes
        }
    }
}
// placement { ing_owner: cooperative(pool = ing) where async_io; }
```

- **Buffer reuse & view lifetime**: `Reader` owns the UDP socket and a single buffer of capacity `cap`. `next()` binds lazily on the first call, overwrites the internal buffer in place, and returns a zero-copy view (`BytesView`). Because the view aliases the internal buffer, it remains valid only until the next `next()` call—parse or copy out any data you need to keep before the next iteration.
- **`async_io` integration**: On a `where async_io` pool, `next()` parks on `EPOLLIN` (woken directly by the kernel with zero idle CPU and no polling interval).
- **Error handling**: Because `next()` parks until a datagram arrives, it only fails on an initial `bind` error or a broken socket. Always handle it with `or raise` rather than `or discard`.

> [!TIP]
> **UDP as a Bus Transport**: Raw `std::io::udp` sockets are distinct from Hale's typed message bus. To route bus topics over UDP or Unix domain sockets across processes, use the `udp://host:port` or `unix://` substrate transport bindings (see [The bus](../services/bus.md)).

---

## TLS Client & TCP Dialing (`std::io::tls` and `std::io::tcp`)

### Establishing a TLS Connection

`std::io::tls::connect` performs a TCP connection and a TLS handshake (TLS 1.2 or later) (including SNI and certificate verification against the system trust store via platform OpenSSL) in a single call:

```hale,fragment
let h = std::io::tls::connect("example.com", 443) or raise;
std::io::tls::send_bytes(h, std::bytes::from_string(
    "GET / HTTP/1.0\r\nHost: example.com\r\n\r\n"));
let resp = std::io::tls::recv_bytes(h, 4096);   // Bytes
println(std::str::from_bytes(resp));
std::io::tls::close(h);
```

To serve TLS, give the server a `std::io::tls::ServerOptions`: `std::http::Server { tls }` serves HTTPS ([HTTP](http.md#serving-https-tls)), and `std::io::tcp::Listener { tls }` and `std::io::tcp::Connections { tls }` hand their handlers a connection that reads and writes through the TLS session. A server connection's handle (`Accepted.tls`, `Stream.tls`) works with every `std::io::tls` call a client handle does.

### TLS Options and Post-Quantum Key Exchange

`connect` offers the key exchange groups `X25519MLKEM768:X25519:P-256` and accepts TLS 1.2 or later (an `Options` asks for TLS 1.3 unless it says otherwise). The first is a hybrid of the post-quantum ML-KEM-768 and X25519, so a recording of today's traffic cannot be decrypted later by a quantum computer. OpenSSL has it from 3.5 (Ubuntu 26.04, Debian 13, Homebrew's `openssl@3`, and the toolchain image `ghcr.io/hale-lang/hale`, whose base is Ubuntu 26.04); linked against an older OpenSSL (Ubuntu 24.04's and Debian 12's are 3.0), the default offers X25519 and P-256 instead, and `hale build` says so once:

```text
warning: this program uses std::io::tls and links OpenSSL 3.0.13 30 Jan 2024, which has no ML-KEM: hybrid post-quantum key exchange (X25519MLKEM768) is unavailable, and the default groups fall back to X25519 and P-256. OpenSSL 3.5 or later offers it.
```

To change anything, build a `std::io::tls::Options` (every field defaults to what `connect` uses) and connect with `connect_with`, `connect_within_with` or `upgrade_with`:

```hale,fragment
// a server with a private CA, which wants a client certificate and speaks HTTP/2
let opts = std::io::tls::Options {
    ca_file: "/etc/myapp/ca.pem",          // instead of the system trust store
    client_cert: "/etc/myapp/client.pem",
    client_key: "/etc/myapp/client.key",   // unencrypted PEM
    alpn: "h2,http/1.1",
};
let h = std::io::tls::connect_within_with("db.internal", 5443, 3s, opts) or raise;
if std::io::tls::alpn_selected(h) == "h2" {
    // speak HTTP/2
}
```

- `groups` lists the key exchange groups as OpenSSL names them. A list you give is exact: a group the linked OpenSSL lacks fails the connect (`err.kind == "unsupported"`, the group and the OpenSSL in `err.detail`), and `hale build` refuses an `Options` literal that requires an ML-KEM group the linked OpenSSL lacks. Write `?X25519MLKEM768` to offer a group only where it exists.
- `min_version` is `"1.3"` by default in an `Options`; `"1.2"` reaches a server that has not moved to TLS 1.3, as plain `connect` does.
- `peer_cert_sha256(h)` is the SHA-256 of the server certificate's DER, the `tls-server-end-point` channel binding SCRAM authentication asks for (for a certificate signed with SHA-256).

### Connection Deadlines and Retries

Plain `connect` (`std::io::tcp::connect` and `std::io::tls::connect`) makes a single connection attempt:
- If no server is listening on the target port, `connect` fails immediately with `err.kind == "connection_refused"`.
- If the remote host is blackholed or a firewall silently drops the `SYN` packet, plain `connect` waits for the OS kernel timeout (~2 minutes).

Use `connect_within` and `connect_wait` to control dial behavior:

| Function | Behavior |
|---|---|
| `std::io::tcp::connect(host, port)` | Single attempt; fails immediately on `connection_refused`, waits for OS timeout on silent drop |
| `std::io::tcp::connect_within(host, port, deadline)` | Single attempt bounded by `deadline`; fails with `err.kind == "timeout"` on expiry or immediately on `connection_refused` |
| `std::io::tcp::connect_wait(host, port, wait_duration)` | Retries `connection_refused` until `wait_duration` expires (useful when spawning a local peer process that is still starting up) |
| `std::io::tls::connect_within(host, port, deadline)` | Bounds both the TCP connection and the TLS handshake by `deadline` (`err.kind == "timeout"` on expiry) |

```hale,fragment
let fd = std::io::tcp::connect_within("10.0.0.7", 5432, 2s) or raise;
let h  = std::io::tls::connect_within("api.example.com", 443, 3s) or raise;
```

### IPv4, IPv6, and `async_io` Behavior

- **IPv4 and IPv6**: All TCP, TLS, and UDP functions accept both IPv4 and IPv6 addresses. IPv6 literals may be written bare (`"::1"`) or bracketed (`"[::1]"`). Connecting to a hostname attempts every resolved address in order, so `"localhost"` connects to either IPv4 or IPv6 loopback. When stopping an IPv6 listener via `std::io::tcp::stop`, its default name uses brackets (`"[::1]:8080"`).
- **Non-blocking `async_io` coroutines**: When executed on a `where async_io` pool, TCP dials (`connect_within`, `connect_wait`), TLS handshakes, `send_bytes`, and reads park only the calling coroutine while other coroutines on the pool continue running.
- **TLS receive timeouts**: `std::io::tls::set_recv_timeout(h, 5s) or raise` bounds read operations. When a timeout is configured, `recv_into` returns the `-2` ("timed out, retryable") sentinel on timeout so long-lived clients can perform periodic keep-alive work.

### Resolving a Name (`std::net::resolve`)

`std::net::resolve(host)` answers every address the system resolver gives for a name, IPv4 and IPv6, as text in the resolver's order. A program that must decide where a name points, such as a fetch that refuses loopback and private ranges, checks each address and then dials one of those same addresses, so the name cannot resolve somewhere else between the check and the connection:

```hale
fn main() {
    let addrs = std::net::resolve("localhost") or raise;
    for a in addrs {
        println(a);                    // 127.0.0.1 and/or ::1
    }
    let missing = std::net::resolve("no-such-host.invalid") or {
        println(err.kind);             // not_found
        return;
    };
}
```

It returns a `bounded[String; 32]` (at most 32 addresses). A failure is an `IoError` whose `kind` says why: `not_found` (no such name, or no address for it), `temporary_failure` (the resolver could not answer now), `invalid` (an empty or malformed host), and `detail` carries the resolver's message. A literal address resolves to itself. The lookup is not bounded, as a dial's is not; on a `where async_io` pool it parks the calling coroutine, and anywhere else it holds the thread. Under `target wasm` the namespace is refused at check: the browser has no resolver. `std::net` is experimental (`spec/stability.toml`).

---

## Socket Options (`std::io::sockopt`)

All socket option setters (`set_recv_timeout`, `set_send_timeout`, `set_nodelay`, `set_rx_timestamps`, `set_option_int`, `set_option_bool`) are `fallible(IoError)` and require an `or` handler at the call site.

`std::io::sockopt` exposes platform-specific socket constants as zero-argument functions for use with `std::io::udp::set_option_int`, `set_option_bool`, and `get_option_int`:

```hale,fragment
std::io::udp::set_option_bool(
    fd, std::io::sockopt::SOL_SOCKET(),
    std::io::sockopt::SO_REUSEADDR(), true) or raise;
```

For TCP sockets, disable Nagle's algorithm with `std::io::tcp::set_nodelay(fd, true) or raise`.

Next: [Cryptography, Hashing & Randomness](./crypto.md).
