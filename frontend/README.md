# HungryAyam Frontend (SolidJS)

SolidJS + TypeScript + Vite + Bulma, managed with **Deno**.

## Commands

```bash
deno install        # install dependencies
deno task dev       # dev server on http://localhost:3000
deno task build     # production build into dist/
deno task serve     # preview the production build
```

The dev server proxies `/api` and `/setup` to a backend on `http://localhost:3001`
(see `vite.config.ts`), so run the backend locally with `BIND_ADDR=127.0.0.1:3001`.

In production the `Dockerfile` builds `dist/` and serves it with nginx (`nginx.conf`),
which also proxies the API to the backend container.

## Structure

```
src/
├── pages/        # Route-level views (Orders, Restaurants, MenuEditor, Statistics, Admin, …)
├── components/   # UI components
├── layouts/      # Page shell
├── stores/       # Reactive state (SolidJS stores)
└── lib/          # Helpers (availability, live updates, drag & drop, …)
```

## Types

API types are generated from the Rust structs (`#[ts(export)]`) into `backend/bindings/`
and imported through the `@bindings/*` alias. Don't edit them by hand.

## Environment

| Variable | Description |
|---|---|
| `VITE_APP_TITLE` | App name shown in the UI and browser tab |
| `VITE_APP_IMAGE_URL` | Optional default image |
