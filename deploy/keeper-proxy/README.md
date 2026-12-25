# keeper-proxy (PG-PROXY-ACCESS)

Design: `docs/proposals/2026-10-08-pg-proxy-access.md`. Same pattern as omnigraph.

The 192.0.2.x placeholder addresses in `nginx.conf` fail closed (no real peer matches them); substitute the actual LAN/edge addresses before go-live.

## Going live (each step needs its parked router item; D-759 option A = mutual TLS on the LAN hop)
0. Operator (shared "internal hop CA", also used by the omnigraph hop):
   `mint-certs.sh ca <offline-ca-dir>` once; `mint-certs.sh server <ca-dir> deploy/keeper-proxy/tls keeper.example.invalid
   192.0.2.10`; `mint-certs.sh client <ca-dir> <edge-dir>` once for the Caddy edge. `tls/` is git-ignored.
   Copy `ca.crt client.crt client.key` to the Caddy host at `/usr/local/etc/caddy/internal-ca/` (root-only).
1. PG-PROXY-LISTENER: `docker compose -f deploy/keeper-proxy/docker-compose.yml up -d` on keeper.example.invalid, then
   `curl -s http://127.0.0.1:8789/healthz` → `ok`, and
   `curl --cacert tls/ca.crt --cert tls/client.crt --key tls/client.key https://keeper.example.invalid:8788/v1/whoami` → 401
   (TLS ok, no bearer), while `curl --cacert tls/ca.crt https://keeper.example.invalid:8788/v1/whoami` fails the handshake.
2. PG-PROXY-VHOST (site router; the vhost file goes in the Server repo's Caddy vhost directory, `<caddy-vhost-dir>`):
   ```
   [DOMAIN] {
       import secure_headers
       @outside not remote_ip 192.0.2.0/24 198.51.100.0/24 <LAN IPv6 prefix>
       respond @outside 403
       reverse_proxy https://keeper.example.invalid:8788 {
           transport http {
               # Caddy >= 2.9: tls_trust_pool file <ca>; older Caddy: tls_trusted_ca_certs <ca>
               tls_trust_pool file /usr/local/etc/caddy/internal-ca/ca.crt
               tls_server_name keeper.example.invalid
               tls_client_auth /usr/local/etc/caddy/internal-ca/client.crt /usr/local/etc/caddy/internal-ca/client.key
           }
       }
   }
   ```
   The address blocks here are documentation ones (RFC 5737 for IPv4, RFC 3849 for the IPv6 prefix):
   swap in the real LAN ranges at go-live.
   Never `tls_insecure_skip_verify`: the sidecar cert is checked against the keeper-proxy CA only (not the
   system pool) and must name `keeper.example.invalid`.
   No Authelia (it would block MCP clients). Auth = the keeper's per-principal bearer, inside TLS.
   The Caddy -> sidecar hop is mutual TLS (D-759 A); the sidecar also accepts only the edge IP (192.0.2.11,
   check it) and 127.0.0.1. Fallback if the operator declines the CA: option B (plain hop, as omnigraph, plus an
   OPNsense rule allowing 8788 only from the edge).
3. Check from each remote L1: MCP env `PG_URL=https://[DOMAIN]`,
   `PG_TOKEN_FILE=~/.config/plangraph/<name>.token` → `whoami` answers with its principal.
4. PG-PROXY-CUTOVER: retire the legacy serve endpoint (`tailscale serve --https=<legacy-port> off`); remove the ssh relay forced command for `<site>-L1`.

## The owner's write path (PG-ANSWER-UI, step PG-ANSWER-EDGE-LIVE)
The same sidecar passes `/next/api/` to `pg-owner-web.service` over its unix socket (`docs/owner-web.md`).

On this host, in this order:
1. Find the user id under which the sidecar's nginx worker really runs on this host:
   `docker top plangraph-keeper-proxy -eo pid,uid,cmd`, line `nginx: worker process`. With user remapping it is
   neither the id inside the container nor the one of the example. `getent passwd <that id>` on the host must name
   no account that can reach the socket folder.
2. Write it as `proxy_uid` into `owner-web.toml`, with the other settings. The token file has mode 0600.
3. Put the page's host in `nginx.conf` (`$http_host`), the same as `origin` in `owner-web.toml`.
4. Start `pg-owner-web.service`; it creates the socket folder. A folder that docker creates first belongs to root.
5. `docker compose -f deploy/keeper-proxy/docker-compose.yml up -d --force-recreate keeper-proxy`, with
   `OWNER_WEB_SOCKET_DIR` set when `socket` is not in the default folder; then
   `docker exec plangraph-keeper-proxy ls -l /run/owner-web` shows the socket. `nginx.conf` is mounted as a single
   file, so a sidecar that already runs takes a changed one only when it is created again; do the same after every
   later change of the file. The example keeps the forwarding line for `Plangraph-Login`. The owner
   applies that change to the running sidecar in a separate step. The owner’s existing writes can
   save before that step.

Request to the owner of the login proxy, for the vhost of the page (`plan.example.invalid` here):
- Send exactly `GET /next/api/state`, `GET /next/api/history`, `POST /next/api/answer`, `POST /next/api/order`,
  `POST /next/api/undo`, `POST /next/api/later`, `POST /next/api/more` and `POST /next/api/profile` to the sidecar
  (`https://keeper.example.invalid:8788`, the mutual TLS client of step PG-PROXY-VHOST), after the login check
  with second factor. Keep the request's `Host`.
- Remove any `Remote-User` the browser sends before the login check; set it only from the login check.
- Pass the request's `Plangraph-Login` header on unchanged. The page names there the login it made a write
  for, and also sends it on state reads before it knows the login. The state flag `login_header`
  reports whether it arrived. A present write header must name exactly the authenticated
  `Remote-User`.
- Answer 404 for every other path below `/next/api/`.
- On the vhost of the keeper's address, answer 404 for every path below `/next/api/`.

Until the login proxy passes `history`, `later`, `more` and `profile`, it answers them 404. The page then says that the
function is not switched on yet and keeps the text of the reader; answers are saved as before.

Live checks after the step. The routes are `GET /next/api/state`, `GET /next/api/history`,
`POST /next/api/answer`, `POST /next/api/order`, `POST /next/api/undo`, `POST /next/api/later`,
`POST /next/api/more` and `POST /next/api/profile`. Each of the writes, the `POST` ones, must be refused:
1. without a login;
2. with another login than `owner_login`. A reader can save its own `profile` and the configured test login
   can `answer` its test item. Each names its login in `Plangraph-Login`;
3. with a header `Remote-User` sent by the browser, without a login;
4. by the keeper's address;
5. by the clear-text port of the static page;
6. with a foreign `Origin`;
7. by a signed-in guest who sends a `Remote-User` header with the owner's name themselves. The guest is answered
   as the guest: `GET /next/api/state` names the guest with `can_write: false`, and the write gets 403;
8. check both stages of header forwarding:
   - Before the running sidecar forwards the header, state says `login_header: false` even when the
     browser sends it. Owner answer, order, undo, later and more requests that pass the existing
     checks save. Owner and reader profile requests get 403 with `profile not set up yet`. Other
     writes by a reader, the test login or any other login get 403 with `not allowed`. The page hides
     the profile editor and the reader and test login save buttons.
   - After forwarding, state says `login_header: true` with any supplied value. Send a write with
     another login, an empty value, a repeated header or an unreadable value and verify 403 with
     `not allowed` whenever that header reaches the service. Also send a write without the header
     and verify the same missing-header results as before. With one matching header, check the
     owner’s writes, a reader’s profile and the test login’s answer to its configured item.
     The next state read enables the corresponding controls on the open page.

Evidence that nothing was written is the keeper's raw message list, the same before and after:
`GET /v1/messages?trace_id=owner-answer` and the same with `owner-order`, `owner-later`, `owner-more` and
`owner-profile` (past
1000 rows go on with `since=`). `plangraph owner answers` shows only the answers in effect and is no such evidence.

The successful checks show that the routes answer, through the proxy and as the owner: `GET /next/api/state` returns
200 with `can_write: true`, and `GET /next/api/history` returns 200. A sidecar with the old `nginx.conf` answers
404 on routes it does not pass. On one real question as the owner, send a reminder
(`POST /next/api/later`) and take it back, and ask for more information (`POST /next/api/more`) and take that
back; each returns 200. Save the profile once on the page (`POST /next/api/profile`); it returns 200, also after
a change of user, under the other name. Then save one real answer as the owner and have its receiver run `plangraph owner answers --take SEQ`. When
a request fails and the service's journal says `closed a peer that is not the proxy`, `proxy_uid` is wrong.

To prove later that a save is still kept, without the owner's name, set `test_login` and `test_key` in
`owner-web.toml` (`docs/owner-web.md`, "The test login"): the login proxy needs a user of that name, who may
pass to the page like the owner. With it, these writes must be refused too: an answer to any other item, an
order, an undo, `later`, `more` and `profile`; and its answer to the test item must not appear in
`GET /v1/messages?trace_id=owner-answer`.
