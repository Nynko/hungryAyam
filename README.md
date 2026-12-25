# HungryAyam

<p align="center">
  <img src="docs/images/hungry-ayam-banner.png" alt="HungryAyam" width="220" />
</p>

<p align="center">
  <em>Rust + SolidJS + PostgreSQL so your team can decide what to eat for lunch.</em>
</p>

No accounts needed. Share a link, pick your food, done.  
One `docker-compose up` and a handful of env vars away from feeding your whole group.

---

## What it does

- Browse restaurant menus and place orders without creating an account
- Group orders around a session (open → closed → sent to the restaurant → confirmed → finished)
- Send the order to the restaurant by email/SMS and chat with them from the session page
- Live updates: open pages refresh when orders or sessions change
- Track who has paid, and a Statistics page with past orders and spending
- Support for **daily menus** (offers/bundles with slot-based pricing)
- AI-assisted menu creation from photos
- Admin panel to manage restaurants, menus, offers, and users
- Availability rules: restrict items or menus by date, time, or weekday

<!-- Screenshot placeholder -->
<!-- ![Orders view](docs/images/orders-screenshot.png) -->

---

## Stack

| Layer    | Tech                                        |
|----------|---------------------------------------------|
| Backend  | Rust, Axum 0.7, SQLx, PostgreSQL 17         |
| Frontend | SolidJS, TypeScript, Vite, Bulma CSS        |
| Build    | Docker (multi-stage), docker-compose        |
| Auth     | HttpOnly cookies, Argon2, role-based access |

TypeScript types are auto-generated from Rust structs via `#[ts(export)]`.

---

## Project structure

```
HungryAyam/
├── backend/
│   ├── src/
│   │   ├── features/        # Business modules (restaurant, menu, offer, order, stats…)
│   │   ├── types/           # Validated newtypes (Name, PriceCents, …)
│   │   ├── scheduler/       # Background jobs (menu reset, session auto-close/finish, SMS fallback)
│   │   └── auth/            # Session & role middleware
│   ├── migrations/          # SQL migrations (SQLx embedded)
│   └── bindings/            # Auto-generated TypeScript types
├── frontend/
│   └── src/
│       ├── pages/           # Route-level views
│       ├── components/      # UI components
│       ├── stores/          # Reactive state (SolidJS)
│       └── lib/             # Utilities (availability, API…)
└── hungry_ayam_derive/      # `#[domain_struct]` macro (generates Create/Update structs)
```

---

## Access model

- **Site password** — a shared password gates ordering and managing; menus, sessions, orders and statistics can be read without it
- **Guests** — enter the site password, pick a name, and start ordering. No registration.
- **Password users** — guests can upgrade to a named account. Only an admin can grant the Editor or Admin role, which unlocks management features.

---

## Configuration

Copy `.env.example` to `.env` and adjust:

| Variable           | Description                                           |
|--------------------|-------------------------------------------------------|
| `POSTGRES_USER`    | PostgreSQL username                                   |
| `POSTGRES_PASSWORD`| PostgreSQL password                                   |
| `POSTGRES_DB`      | PostgreSQL database name                              |
| `APP_PORT`         | Host port for the frontend (default: `8080`)          |
| `VITE_APP_TITLE`   | App name shown in the UI and browser tab              |
| `APP_BASE_URL`     | Public URL, used in notification links (default: `http://localhost:8080`) |
| `VITE_APP_IMAGE_URL`| Optional default image shown in the UI               |
| `ANTHROPIC_API_KEY`| Required for AI-assisted menu scanning from photos    |
| `ANTHROPIC_MODEL`  | Optional Claude model override (default: `claude-sonnet-5`) |
| `SECURE_COOKIES`   | Set to `false` for local HTTP dev (default: `true`)   |
| `CORS_ORIGIN`      | Allowed CORS origin — only needed for local dev       |
| `BIND_ADDR`        | Backend bind address (default: `0.0.0.0:3000`)        |

**Restaurant notifications (optional)** — leave unset to disable:

| Variable | Description |
|---|---|
| `SMTP_HOST`, `SMTP_PORT`, `SMTP_USER`, `SMTP_PASSWORD`, `SMTP_FROM` | SMTP server for order emails |
| `NOTIFICATION_SECRET` | Signs notification links; required for SMS confirmation and the OVH fallback |
| `INCOMING_SMS_TOKEN` | Bearer token for `/api/incoming-sms` (restaurant replies) |
| `OVH_APPLICATION_KEY`, `OVH_APPLICATION_SECRET`, `OVH_CONSUMER_KEY`, `OVH_SMS_SERVICE_NAME` | OVH SMS fallback sender |
| `OVH_SMS_SENDER`, `OVH_ENDPOINT` | Optional OVH sender name and API endpoint |

---

## Running locally

```bash
# Full stack (database + backend + nginx frontend) on http://localhost:${APP_PORT:-8080}
docker compose up        # or: podman compose up

# Frontend dev server (http://localhost:3000), proxies /api to a backend on :3001
cd frontend && deno install && deno task dev
```

Requires Docker (or Podman) and Deno. See [`frontend/README.md`](frontend/README.md) and [`backend/README.md`](backend/README.md) for details.

---

<p align="center">
  <img src="docs/images/cool-chicken.png" alt="" width="120" />
</p>
