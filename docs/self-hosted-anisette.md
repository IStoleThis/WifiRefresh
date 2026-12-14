# Using your own anisette server

Signing in to Apple needs "anisette" data, a set of headers that make your computer look
like a real Apple machine. If Apple's ADI library isn't available on your computer,
Impactor gets these headers from a remote anisette v3 server. By default that's a public
server. This fork lets you use one you run yourself, which helps if the public server is
down or you'd rather not depend on it.

## 1. Run anisette-v3-server

The simplest way is Docker (command from the
[anisette-v3-server README](https://github.com/Dadoum/anisette-v3-server)):

```sh
docker run -d --restart always --name anisette-v3 -p 6969:6969 \
  --volume anisette-v3_data:/home/Alcoholic/.config/anisette-v3/lib/ \
  dadoum/anisette-v3-server
```

The README also explains how to build it without Docker.

## 2. Point Impactor at it

- **App:** Settings → **Anisette Server** → enter `http://localhost:6969` → **Save**.
  **Use Default** goes back to the built-in server.
- **CLI (saved, shared with the app):** `plumesign account anisette http://localhost:6969`.
  Run `plumesign account anisette` to see which server is in use, and add `--reset` to
  clear it.
- **One command only:** `plumesign --anisette-url http://localhost:6969 <command>`.
- **Environment:** `IMPACTOR_ANISETTE_URL=http://localhost:6969`.

If more than one is set, the order is: `--anisette-url`, then `IMPACTOR_ANISETTE_URL`,
then the saved setting, then the built-in default.

## Notes

- `localhost:6969` on its own is accepted and treated as `http://localhost:6969`.
- Plain `http://` servers work. Provisioning switches to `ws://` for them, and to `wss://`
  for `https://` ones. Keep a plain-HTTP server on localhost or your own network.
- If logins start failing after you switch servers, use **Settings → Reset Anisette Data**
  so Impactor provisions again with the new server.
- If Apple's ADI library is present in Impactor's settings folder
  (`~/.config/PlumeImpactor/lib/<arch>/libstoreservicescore.so`), Impactor uses it
  locally and doesn't contact any server.
