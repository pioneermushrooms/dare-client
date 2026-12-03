# Run a browser client for your zone

This package puts a SubSpace client on your zone's website, so a player can open a page and
fly with no download and no install. It is the game client, built for the browser, and a
small gateway that carries its packets to your zone.

The client is the browser build of [dare-client](https://github.com/subspace-foundation/dare-client),
a fork of DangerMouse's [Open SubSpace](https://github.com/DangerMouseUK/oss-client) client. It
is written in Rust and runs in the browser through WebAssembly and WebGPU.

```
 browser ──HTTPS──▶ your web server: play/   (the page and the game, static files)
    │
    └──WebTransport (UDP 4443)──▶ gateway ──UDP──▶ your zone (e.g. port 5000)
```

Browsers cannot send plain UDP, so the page opens a WebTransport session (HTTP/3, over QUIC)
to the gateway. The gateway gives each player their own UDP socket to the zone and relays
datagrams both ways. It only ever talks to the one zone you configure.

## Get it

Download `subspace-browser-client-<version>.tar.gz` from the
[releases](https://github.com/subspace-foundation/subspace-browser-client/releases) and unpack
it. The tarball has everything below, the built game (`play/pkg/`) included. The
[subspace-browser-client](https://github.com/subspace-foundation/subspace-browser-client)
repository holds the same files without the built game, for reading and for tracking changes;
they are generated from dare-client's `web/package/`, so send changes there.

## What you need

- **A zone that lets in VIE clients**, the kind SubSpace 1.34 is. On SubspaceServer that is
  `AllowVIE = 1` under `[Listen]` in `conf/global.conf`. The browser build has been tested on
  SubspaceServer. The same client plays ASSS and oss-server zones natively, but the browser
  build hasn't been tried on them yet.
- **A website with HTTPS**, on any server you can drop static files on (Caddy, nginx, Apache…).
- **A machine for the gateway** that can reach the zone over UDP, with Python 3.10+ or Docker,
  and **a UDP port** that players can reach (4443 below). Open it in the host firewall *and*
  your provider's firewall. It's UDP, not TCP.
- **A TLS certificate for the gateway's hostname**, signed by a real CA. If the gateway runs
  on the web server, the website's own certificate works.
- Players need **desktop Chrome or Edge** (or another browser with both WebGPU and
  WebTransport). The page says so if theirs can't run it.

## Set it up

### 1. Put `play/` on your website

Copy the `play/` folder to your web server so it is served at, for example,
`https://zone.example.org/play/`. `examples/Caddyfile` and `examples/nginx.conf` have the few
lines needed. Make sure `.wasm` files are served as `application/wasm` and compressed: the game
is about 8 MB, or 2–3 MB compressed.

### 2. Edit `play/config.json`

The page ships with `zone` and `gateway` blank and won't start until both are set; it says
which is missing. Nothing in the package points at any zone of its own.

```json
{
  "name": "My Zone",
  "zone": "zone.example.org:5000",
  "gateway": "https://zone.example.org:4443/play/transport",
  "security": "vie",
  "checksum": "auto"
}
```

| Key | What it is |
|---|---|
| `name`, `blurb` | The page's title and the line under it. |
| `zone` | Your zone as `host:port`, the address players would type into a client. The game refuses any other address (a redirect to another zone, say), since the gateway reaches only this one. |
| `gateway` | The gateway's address: `https://<gateway host>:<UDP port>/play/transport`. The host must match the gateway's certificate. |
| `certHash` | Leave empty. Only for a gateway using `--self-signed` (see *Try it on one machine*). |
| `security` | `vie` (default), or `opensec` if your zone offers Open SubSpace's OpenSec. The browser uses the one you name; it can't fall back from one to the other. |
| `checksum` | What the client answers the zone's security check with. `auto` (default) sends zero, like the 1.34 client. `keyed` sends the keyed executable checksum, for zones that check it (SubspaceServer reports a zero to its staff as a mismatch). `zero` always sends zero. |
| `arena` | The arena to start in; empty for the zone's public arena. Players can type another, and `?arena=` in the page's address fills it in. |
| `links` | Optional `website`, `register` and `forgot` addresses, shown on the page and used by the game's own account dialogs. |
| `logUrl` | Optional. When set, the game's console log (connecting, performance figures every 10 s, errors; never chat, keys or passwords) is posted there every 30 s, for looking into lag reports. Leave it empty to send nothing. |

### 3. Run the gateway

With Docker, edit the three `EDIT` lines in `gateway/compose.yaml`, then:

```sh
cd gateway && docker compose up -d
```

Or with Python directly:

```sh
python3 -m venv .venv && .venv/bin/pip install -r gateway/requirements.txt
.venv/bin/python gateway/gateway.py --bind 0.0.0.0 --port 4443 \
  --zone 127.0.0.1:5000 --origin https://zone.example.org \
  --cert /etc/letsencrypt/live/zone.example.org/fullchain.pem \
  --key /etc/letsencrypt/live/zone.example.org/privkey.pem
```

`gateway/subspace-gateway.service` does the same as a systemd unit. The options:

| Option (environment variable) | Meaning |
|---|---|
| `--zone` (`GATEWAY_ZONE`) | The zone's game port, `host:port`. Usually `127.0.0.1:5000`, with the gateway on the zone's machine. |
| `--origin` (`GATEWAY_ORIGIN`) | The page's origin, e.g. `https://zone.example.org`. Sessions from any other page are refused. Repeat it, or separate with commas, for several. |
| `--bind`, `--port` (`GATEWAY_BIND`, `GATEWAY_PORT`) | Where to listen for UDP. The default `127.0.0.1` only takes local players; use `0.0.0.0` or the public IP. |
| `--cert`, `--key` (`GATEWAY_CERT`, `GATEWAY_KEY`) | The TLS certificate chain and key, PEM. A renewed certificate is picked up within 10 minutes, with no restart. |
| `--path` (`GATEWAY_PATH_PREFIX`) | The path the page asks for (default `/play/transport`). |
| `--self-signed DIR` (`GATEWAY_SELF_SIGNED`) | Makes a 13-day certificate instead of `--cert/--key` and prints its hash. For testing only. |

It allows 64 players at once and 250 packets a second per player, and drops a player after
45 seconds of silence. Those are constants at the top of `gateway.py`.

**Using Caddy's certificate:** Caddy keeps it under its data directory, e.g.
`/var/lib/caddy/.local/share/caddy/certificates/acme-v02.api.letsencrypt.org-directory/zone.example.org/`
(`zone.example.org.crt` and `.key`). Point `--cert` and `--key` at those files. The gateway
needs read access to them, or a copy.

### 4. Play

Open `https://zone.example.org/play/`, type a name and password, and press Enter. If the zone
doesn't know the name, the client asks whether to create it, as any client does.

## Things to know as an operator

- **Every browser player reaches your zone from the gateway's address.** With the gateway on
  the zone's machine, the zone sees them all as `127.0.0.1`. IP bans, per-IP connection limits
  and "same IP" alerts will treat all browser players as one player. Use name or machine-ID
  rules, or raise the per-IP limit for that address.
- Players' maps, LVZ and news are kept in their browser, per zone, so a second visit starts
  faster. Their game settings (Options, then Save) are kept there too, per name.
- Leaving the zone (Esc, then Q, or a lost connection) brings the player back to the page.

## Try it on one machine

You can run all of it on your own computer without a certificate. Run a zone on
`127.0.0.1:5000`, then:

```sh
.venv/bin/python gateway/gateway.py --zone 127.0.0.1:5000 --origin http://localhost:8000 --self-signed ./certs
```

It prints a hash. Put it in `play/config.json` as `certHash`, with
`"gateway": "https://127.0.0.1:4443/play/transport"` and `"zone": "127.0.0.1:5000"`.
Then serve the package's folder:

```sh
python3 -m http.server 8000
```

Open <http://localhost:8000/play/> in Chrome. A self-signed certificate lasts 13 days (browsers
accept no longer), so restart the gateway and update the hash when it runs out. Use a real
certificate for a public page.

## Licence and credit

The client is free software under the **GNU General Public License, version 2 or later**
(`LICENSE`). The shared core crates it is built on, [oss-core](https://github.com/subspace-foundation/oss-core),
are MIT. `SOURCE.txt` and `play/build.json` record the exact commits this package was built
from, and the page's footer links to them.

- **Keep the footer's source and licence links** when you restyle the page. Serving the game
  is distributing it, and the GPL asks that its players can get the source.
- **If you change the client**, publish your changed source and build with
  `SOURCE_URL=https://github.com/you/your-fork web/package.sh`, so the link points at it.
- The bundled graphics and sounds are the original SubSpace/Continuum artwork and are **not**
  covered by the GPL. `ASSETS.md` explains where they come from.

Built on DangerMouse's [Open SubSpace](https://github.com/DangerMouseUK/oss-client) client and
core. Open SubSpace is an independent, compatible implementation and is not affiliated with
the authors of SubSpace or Continuum.

## Building it yourself

From a dare-client checkout, with [oss-core](https://github.com/subspace-foundation/oss-core)
checked out beside it as `../oss-core`, at the commit named in dare-client's `oss-core.rev`:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
web/package.sh            # writes dist/subspace-browser-client-<version>.tar.gz
```
