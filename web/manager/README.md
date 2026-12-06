# FPT ProtectManager UI

React + TypeScript + Material UI management console for `fpt-manager`.

## Development

```bash
cd web/manager
npm install
npm run dev
```

Vite proxies `/api` to `http://127.0.0.1:3920`. Start the backend with a local
database and bootstrap administrator:

```bash
FPT_PM_ADMIN_PASSWORD=change-me \
  cargo run --bin fpt-manager -- \
  --pm-db /tmp/fpt-pm.sqlite \
  --ui-dir web/manager/dist \
  --protect-server-url http://127.0.0.1:3000
```

The first startup creates the configured administrator when the PM database has
no users. If `FPT_PM_ADMIN_PASSWORD` (or `--admin-password`) is omitted, a random
password is printed once to stderr.

## Production build

```bash
cd web/manager
npm ci
npm run build
```

Serve `web/manager/dist` with:

```bash
fpt-manager --ui-dir /usr/local/share/fpt/manager ...
```

The Rust service serves static assets and falls back to `index.html` for client
routes. The API is available under `/api`; legacy `/pm` routes remain available
for automation.

## API and desktop shells

All HTTP access is centralized in `src/api/client.ts`. The base URL is
`VITE_API_BASE` (default `/api`), and the session token store is behind
`src/platform.ts`. A future Tauri or Electron shell can replace the token store
with an OS keychain implementation and point `VITE_API_BASE` at the remote
ProtectManager without changing pages or components. No Node.js APIs are used by
the React application.

## Security model

- Login creates an opaque server-side session; only its SHA-256 hash is stored.
- Agents are validated and handshaken with `agent.health` on create/update.
- Host, protection, and schedule forms mirror the server-side validation.
- The Jobs page can create ad-hoc backup tasks without a saved protection.
- Passwords are hashed with Argon2.
- Sessions expire after `--session-ttl-secs` (default 12 hours).
- Roles: `viewer` (read), `operator` (read/run/edit), `admin` (all operations and
  user management).
- Static service tokens from `--token` / `--tokens-file` continue to work for
  automation.
