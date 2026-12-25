# HungryAyam Backend (Rust)

A **Rust/Axum backend** for a semi-private group food ordering application.

The architecture intentionally prioritizes:

* **Simplicity**
* **Velocity**
* **Explicit evolution paths**

Domain models, database rows, and API DTOs share the same Rust structs by default — a deliberate choice for this stage of development, not a limitation.

---

## 🧱 High-Level Architecture

```
Frontend (SolidJS + Deno)
        |
        | JSON / HTTPS
        ▼
Rust Backend (Axum)
        |
        | SQLx
        ▼
PostgreSQL
```

The backend is the **single authority**:

* All business rules are enforced server-side
* The frontend is considered untrusted
* No direct database access from the frontend

---

## 📁 Project Structure

```
src/
├─ auth/                 # Session tokens, cookies, auth routes, middleware extractors
├─ features/
│  ├─ app_setup/         # First-run admin bootstrap
│  ├─ user/              # Users, roles, guest/password auth
│  ├─ restaurant/        # Restaurant CRUD
│  ├─ item/              # Menu items & tags
│  ├─ menu/              # Menus, sections, section items
│  ├─ order/             # Order sessions, orders, order items, settings
│  ├─ offer/             # Offer slots, constraints, price validation
│  ├─ availability/      # Availability rules (date range, time window, weekdays, holidays)
│  ├─ upload/            # Image upload & WebP conversion
│  ├─ menu_scan/         # AI-powered menu scanning (Claude API, background jobs)
│  ├─ notification/      # Signed order-notification links for the iPhone Shortcut
│  ├─ email/             # SMTP notification emails
│  ├─ sms/               # OVH SMS client (fallback sender, reply polling)
│  ├─ chat/              # Per-session SMS conversation with the restaurant
│  ├─ live/              # Server-Sent Events fed by Postgres NOTIFY
│  └─ stats/             # Statistics page data, cached until invalidated
│
├─ types/                # Validated custom types (Name, Email, PriceCents, …)
├─ traits/, utils/       # Small shared helpers
├─ errors/               # ApiError — typed errors, internal errors logged not exposed
├─ scheduler/            # Background tasks (auto-close/finish sessions, reset menus, SMS fallback)
├─ setup_middleware.rs   # Redirects to /setup until the first admin exists
├─ state.rs              # Shared app state (DB pool, config)
├─ app.rs                # Router & middleware setup
└─ main.rs               # Application bootstrap
```

---

## 🌐 API Overview

All routes are prefixed with `/api/`, except the first-run `/setup`.

| Group | Key endpoints |
|---|---|
| **Auth** | `POST /auth/guest`, `POST /auth/login`, `POST /auth/register`, `GET /auth/me`, `POST /auth/logout` |
| **Admin** | User management, role assignment, magic link generation |
| **Restaurants** | CRUD + active listing |
| **Items & Tags** | CRUD, batch create, restaurant-scoped listing |
| **Menus** | CRUD with sections & items, permanent vs. non-permanent menus |
| **Order Sessions** | Lifecycle (see below), per-restaurant settings, `GET/POST /order-sessions/:id/messages` (chat) |
| **Orders** | Create, list (mine / all / summaries), mark items paid |
| **Offers** | Slots & constraints, price validation, activate/deactivate |
| **Availability** | Rules assignable to restaurants, menus, items, or offers |
| **Uploads** | `POST /uploads` — auto-resized WebP images |
| **Menu Scan** | `POST /menu-scan` starts a job, `GET /menu-scan-jobs/:id` polls it |
| **Notifications / SMS** | `GET /verify-notification`, `GET /confirm-sms`, `POST /incoming-sms`, admin email/SMS settings |
| **Live** | `GET /live` — Server-Sent Events announcing what changed |
| **Stats** | `GET /stats` — data for the Statistics page |
| **Setup** | `GET /setup`, `POST /setup` (no `/api` prefix) — first-run admin bootstrap |

---

## 🔐 Authentication

**Session-token based** — tokens live in the `user_sessions` table and are read from the `Authorization: Bearer` header or the `session_token` cookie.

### Auth methods

| Method | Description |
|---|---|
| **Guest (NameWithCookie)** | Name only, no password, 30-day session |
| **Password** | Email + Argon2 password hash, 7-day session |

### Roles

| Role | Capabilities |
|---|---|
| _(unauthenticated)_ | Site access gate only |
| **User** | View menus, create orders |
| **Editor** | + Create/edit restaurants, menus, items, offers, order sessions |
| **Admin** | + User management, role assignment, site settings |

### Site access gate

A shared site password (SHA-256 hashed, stored in `app_settings`) lets external visitors access the app. Grants a `site_access` cookie (365 days). Shareable magic links supported.

### Editor role

Only an admin grants the Editor (or Admin) role, from the Admin page. Only password-authenticated users can have a role.

### Audit trail

Changing a session's status requires a logged-in user (a guest name is enough). Every status change is recorded in `order_session_status_changes` with who made it: that user, the scheduler, or the iPhone Shortcut. `updated_by` columns hold a real user, or `NULL` when the change was not made by one.

---

## 🧠 Core Model Strategy

Each concept (e.g. `Restaurant`) is represented by **one Rust struct** that currently serves three roles:

1. **Domain model** — business truth
2. **Database row** — `sqlx::FromRow`
3. **API DTO** — TypeScript bindings via `ts-rs`

Type aliases express architectural intent without duplication:

```rust
pub type UserRow = User; // repository layer (features/user/db_model.rs)
```

Two macros keep this cheap:

* **`#[domain_struct(create, update(all_optional))]`** (`hungry_ayam_derive`) generates `CreateX` / `UpdateX` input structs from the domain struct — see [`hungry_ayam_derive/README.md`](../hungry_ayam_derive/README.md).
* **`validated_type!` / `validated_enum!`** (`src/types/validated.rs`) define newtypes like `Name` or `PriceCents` that validate on JSON deserialization *and* on DB decode. Repositories use `sqlx::query_as!` with type overrides (`name as "name: Name"`) to read straight into domain structs.

### Evolution path

| Scenario | Action |
|---|---|
| DB schema diverges from domain | Remove `sqlx::FromRow`, introduce `RestaurantRow`, add conversion |
| API shape diverges from domain | Remove `TS`/`#[ts(export)]`, introduce `RestaurantDto`, map explicitly |
| Both diverge | Domain stays pure; repository and API each get their own types |

No large refactors required — the architecture already shows where and how to split.

---

## ✨ Notable Features

### AI-Powered Menu Scanning

* `POST /api/menu-scan` (up to 10 images × 10 MB) starts a background job; poll it with `GET /api/menu-scan-jobs/:id`
* Uses Claude (`claude-sonnet-5` by default, override with `ANTHROPIC_MODEL`) to extract sections, items, tags, and prices from menu photos
* Daily rate limits: 20 global / 5 per user

### Restaurant Notifications

* When a session is sent, the restaurant contact gets an email (SMTP) that an iPhone Shortcut turns into an SMS
* The Shortcut confirms via `GET /api/confirm-sms`; if it doesn't in time, the scheduler sends the SMS through OVH
* Restaurant replies arrive via `POST /api/incoming-sms` or OVH polling and show up in the session chat

### Live Updates

Postgres triggers `NOTIFY` on changes; `GET /api/live` relays them to open pages as Server-Sent Events, which then refetch the affected data.

### Image Upload & Optimisation

* Accepts JPEG, PNG, WebP, GIF (max 10 MB)
* Auto-resized to max 1200×1200 px (Lanczos3)
* Converted to **WebP** (quality 82) and stored in `/uploads/`

### Offers / Deals System

A flexible pricing model for fixed-price menus (e.g., "menu du jour"):

* **Offer** — base price, optional menu link
* **Slots** — e.g., Starter / Main / Dessert, each with min/max item counts and a flat supplement
* **Constraints** — filter allowed items per slot (by item, tag, or menu section), each with an optional per-item supplement
* Price is validated server-side before order creation

### Availability Rules

Rules are assignable to restaurants, menus, items, and offers:

* Date range (`valid_from` / `valid_to`)
* Daily time window (`start_time` / `end_time`, supports overnight ranges)
* Weekday filter (ISO 8601: Mon=0 … Sun=6)
* Master `active` toggle

### Order Session Lifecycle

```
Open → Closed → Confirmed → Finished               (manual)
Open → Closed → Requested → Confirmed → Finished   (manual send request)
Open → Closed → SmsSent   → Confirmed → Finished   (SMS confirmed by Shortcut / OVH fallback)
Any non-terminal state → Cancelled
```

* Sessions auto-close after `duration_minutes` and auto-finish at the end of the pickup day (background scheduler)
* Finished and Cancelled are terminal
* Non-permanent menus auto-reset after a session closes
* Per-restaurant: order limit and minimum order price

---

## 🗄️ Database & Migrations

* Managed via **SQLx migrations** (`migrations/`)
* Schema lives in SQL, not Rust — versioned and repeatable
* After changing a `query!` / `query_as!`, run `cargo sqlx prepare` to refresh `.sqlx/`

Key tables: `app_settings`, `users`, `user_sessions`, `restaurants`, `menus`, `menu_sections`, `menu_section_items`, `items`, `tags`, `item_tags`, `order_sessions`, `orders`, `order_items`, `offers`, `offer_slots`, `offer_slot_constraints`, `availability_rules`, `restaurant_order_settings`, `scheduled_task_log`, `menu_scan_jobs`, `notification_events`, `session_messages`, `ovh_incoming_processed`

---

## ⚙️ Key Dependencies

| Crate | Purpose |
|---|---|
| `axum` 0.7 | Web framework |
| `tokio` 1 | Async runtime |
| `sqlx` 0.8 | SQL toolkit (compile-time verified queries, Postgres) |
| `serde` / `serde_json` | Serialization |
| `ts-rs` 7 | TypeScript type generation |
| `argon2` | Password hashing |
| `image` / `webp` | Image processing & WebP encoding |
| `reqwest` 0.12 | HTTP client (Claude and OVH APIs) |
| `lettre` | SMTP notification emails |
| `hmac` / `sha2` | Signed notification links |
| `chrono-tz` | Restaurant time zones |
| `tracing` | Structured logging |
| `anyhow` / `thiserror` | Error handling |

---

## ⚠️ Error Handling

* Internal logic uses `anyhow`
* Public API returns a typed `ApiError`
* Internal errors are logged (via `tracing`), never exposed to clients

---

## 🎯 Design Philosophy

* **Clarity over ceremony**
* **Explicit intent over abstraction**
* **Refactor only when necessary**

As long as `Domain == DB == API`, sharing one struct is the simplest and safest option. When that equality breaks, the architecture already shows where and how to split — with no large rewrites required.
