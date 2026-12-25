# Design audit — December 2026

A review of the architecture and code design of the whole repository: backend,
frontend, database schema and deployment. Each finding has a status:

- **Open** — still to do
- **In progress** — being fixed
- **By design** — reviewed and accepted, with the reason
- **Fixed** — done

## Security and authorization

### 1. Anyone can become Editor, and anyone can edit any user — Fixed

- `POST /api/update-user` took the target user's id from the body and never
  looked at who was calling: any guest could rename any user or change their
  email (an admin then can no longer log in).
- `POST /api/auth/toggle-editor` granted Editor to any password user whose
  email matched the configured domain, without checking that the email was
  verified. Combined with the point above: register, set your email to
  `x@<domain>`, toggle, and you are an Editor.

Decision: Editor is granted by an admin only. Done: the self-service toggle,
the eligibility check and the editor email domain are removed (column dropped);
`update-user` is admin-only; the Admin page has a Roles panel to grant roles.

### 2. Guests can create and edit menus — Fixed

`POST /api/menus` and `POST /api/update-menu` only required a logged-in user,
while deleting a menu required Editor. Decision: Editor only. Done.

### 3. Session transitions are attributed to the wrong person — Fixed

Anyone past the site password could cancel, close, request, confirm, finish or
reopen a session, even without a user session. Decision: a guest name is
required at least, so each change has an author (done). Also,
`resolve_user_id` (order routes) and the scheduler's `resolve_system_user`
recorded the oldest user in the database (usually the first admin) as
`updated_by`, so the audit trail blamed the wrong person.

Decision: record who really made each change. Done: every status change goes
through `OrderRepository::set_session_status`, which records it in
`order_session_status_changes` with its actor (`user`, `scheduler` or
`shortcut`). `updated_by` is now nullable and holds a real user or `NULL`;
the stand-in user is gone, including from the scheduler's menu reset.
Changes made before the migration cannot be corrected: only session creation
was copied into the new table.

### 4. The site password does not protect reads — By design

Sessions, orders, menus, items, offers and statistics can be read without the
site password. Accepted: guests may see orders, sessions, menus and the order
summary. The README now says so.

### 5. The site password is weakly protected — Open

- Stored as unsalted SHA-256.
- The `site_access` cookie value *is* the stored hash: reading the database is
  enough to get in, and the value never changes unless the code changes.
- The shareable link `/access/{hash}` also uses that same hash.
- Compared with `==`, not in constant time (`src/auth/routes.rs`).
- No rate limiting on login, site access or guest creation.

### 6. Anyone can log in as any guest by name — By design

Ordering is based on trust: someone may order for someone else.

## Architecture

### 7. Every service error becomes HTTP 500 — Open

`impl From<anyhow::Error> for ApiError` maps all errors to `Internal`, so
validation errors, "you can only move your own orders" (should be 403) and
"not found" (404) all answer 500, are logged as errors, and send raw
sqlx/Postgres messages to the client. Suggested: typed domain errors
(`thiserror`) mapped to status codes.

### 8. The session state machine exists twice — Partly fixed

Status writes are now all in `OrderRepository::set_session_status` (the
scheduler and the Shortcut confirmation used raw `UPDATE`s). Still open: the
scheduler checks the allowed transitions itself instead of going through
`OrderService`, and the "send the notification" code is duplicated between the
`request_session` handler (with inline SQL) and the scheduler.

### 9. Layering is not followed consistently — Open

Raw SQL in route handlers (order, notification), in `aggregate_session_summary`
(a free function taking `&PgPool` in the service file), in chat, stats,
menu_scan and the scheduler. `AppState` exposes the raw `db` pool "for ad-hoc
queries", which invites more of it.

### 10. A "system user" picked as the oldest user — Fixed

See 3.

### 11. Domain structs double as API types — Open

Sharing one struct is a documented choice (`backend/README.md`) while domain,
database and API agree. They no longer do for users: `UpdateUserRequest =
UpdateUser` exposes `auth_method` and `role`, which the repository silently
ignores. A separate request type would make that endpoint honest.

### 12. Mixed REST and RPC routes — Open

About ten routes like `POST /api/update-menu`, `/api/update-order-session`,
`/api/reset-menu` take the id in the body, next to REST routes like
`DELETE /api/menus/:id`.

## Data model

### 13. Deleting items or users fails — Open

`order_items.item_id`, `orders.offer_id`, `orders.user_id`,
`order_sessions.created_by/updated_by` have no `ON DELETE` rule: deleting an
item that has been ordered, or a user with orders, fails on the foreign key and
answers 500. Soft-delete, or snapshot what the orders need.

### 14. Order history is not frozen — Open

Line prices are read live from `items.base_price_cents`
(`order/repository.rs`), while `orders.total_price_cents` is saved at order
time. After a price change, old orders show line prices that do not add up to
their total. Save `name` and `price_cents` on `order_items` when ordering. The
stats already work around it by matching items by name.

### 15. Session status is a bare `smallint` — Open

No `CHECK` constraint ("Enum to be defined by backend"), and value 3 was reused
from the old `Sent`. A Postgres enum or a `CHECK` would enforce it.

## Frontend

### 16. No shared API client — Open

75 raw `fetch` calls in 19 files; the `res.ok` / `res.json()` / `json.success`
handling is repeated about 66 times, and `res.json()` runs before checking the
response, so an nginx HTML error page becomes a JSON parse error. One
`api<T>(path, init)` helper would remove most of it.

### 17. Pages bypass the stores — Open

For example `Orders.tsx` fetches `/api/restaurants` itself although
`restaurantStore` caches it.

### 18. Very large files mixing concerns — Open

Over 1,000 lines each, mixing data access, business rules and UI:
`menuEditorStore.ts`, `RestaurantPage.tsx`, `Orders.tsx`, `orderStore.ts`,
`CartPanel.tsx`; on the backend `order/service.rs` and `order/repository.rs`.

## Smaller issues — Open

- Configuration read in several places (`main`, `CORS_ORIGIN` in `app.rs`,
  `SECURE_COOKIES` in the cookie helpers on every call). A typed `Config` struct
  would replace the eight-argument `build_state(...)` and the
  `.with_incoming_sms_token()` patch.
- `main` calls `.unwrap()` on bind and serve although it returns
  `anyhow::Result`.
- The setup guard answers `/api/*` calls with a 303 redirect to an HTML page
  instead of a JSON error.
- nginx: `add_header` inside `location /assets/` and `/uploads/` replaces the
  server-level security headers for those paths.
- Several database lookups of the same session per request (`AuthUser` does two;
  handlers with both `SiteAccess` and `Option<AuthUser>` repeat them).

## What is solid

Prices computed on the server; the session row is locked before adding or
moving orders; the scheduler wakes on events instead of polling; validated
newtypes; TypeScript types generated from Rust; live updates with keep-alive
and resync; good test coverage.
