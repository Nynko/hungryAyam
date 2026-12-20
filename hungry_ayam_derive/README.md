# Hungry Ayam Derive Macros

Procedural macros used by the HungryAyam backend.

The crate exports a single attribute macro, **`#[domain_struct]`**, which generates
input structs (`CreateX`, `UpdateX`, …) from a domain struct so the shape of
create/update payloads stays in sync with the domain model.

> Validated newtypes (`validated_type!`, `validated_enum!`) are `macro_rules!`
> macros defined in the backend crate — see `backend/src/types/validated.rs`.

---

## `#[domain_struct]`

```rust
use hungry_ayam_derive::domain_struct;

#[domain_struct(create, update(all_optional), unit_create)]
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Item {
    #[create_ignore]
    #[unit_create_ignore]
    #[update_required]
    pub id: Uuid,
    #[update_ignore]
    pub restaurant_id: Uuid,
    pub name: Name,
    pub description: Option<String>,
    pub base_price_cents: PriceCents,
    #[create_ignore]
    pub active: bool,
    #[derived_domain_ignore]
    pub created_at: DateTime<Utc>,
}

// Generates (alongside the original `Item`):
// CreateItem     { restaurant_id, name, description, base_price_cents }
// UpdateItem     { id: Uuid, name: Option<Name>, description: Option<String>,
//                  base_price_cents: Option<PriceCents>, active: Option<bool> }
// UnitCreateItem { restaurant_id, name, description, base_price_cents, active }
```

The original struct is emitted unchanged, minus the helper attributes. Each
generated struct copies the original's `#[derive(...)]` and other struct-level
attributes (e.g. `#[ts(export)]`, `#[serde(...)]`), and keeps each field's
non-helper attributes (e.g. `#[serde(default)]`, doc comments).

### Variants

Each argument is a variant name. It produces a struct named
`{PascalCase(name)}{StructName}`: `create` → `CreateItem`,
`unit_create` → `UnitCreateItem`. Any name works.

| Form | Default for each field |
|------|------------------------|
| `name` / `name(all_required)` | Keep the field's type as-is |
| `name(all_optional)` | Wrap in `Option<T>` (use `#[{name}_required]` to opt out) |

Bare `update` is **not** special: write `update(all_optional)` for a
partial-update struct.

### Field attributes

**Global** (apply to every variant):

| Attribute | Effect |
|-----------|--------|
| `#[derived_domain_ignore]` | Exclude from all variants |
| `#[derived_domain_optional]` | Wrap in `Option` in all variants |
| `#[derived_type(Type)]` | Use `Type` instead of the field's type in all variants |
| `#[derived_nested]` | Prefix inner types with the variant name (`Vec<Section>` → `Vec<CreateSection>`) |

**Per variant** (`{name}` = the variant name, e.g. `create`, `unit_create`):

| Attribute | Effect |
|-----------|--------|
| `#[{name}_ignore]` | Exclude from this variant |
| `#[{name}_optional]` | Wrap in `Option` |
| `#[{name}_required]` | Keep as-is (no `Option` wrap, even with `all_optional`) |
| `#[{name}_type(Type)]` | Use `Type` in this variant |
| `#[{name}_nested]` | Like `derived_nested`, for this variant only |

### Rules

- Ignore attributes are checked first.
- Type resolution: `{name}_type` > `derived_type` > `{name}_nested` / `derived_nested` > original type.
- `Option<T>` fields are never double-wrapped.
- Only structs with named fields are supported.

---

## How it fits in the backend

Domain structs double as DB rows and API DTOs; type aliases mark the role
when needed (e.g. `pub type UserRow = User;`). Repositories read rows straight
into domain structs with `sqlx::query_as!` and type overrides such as
`name as "name: Name"`, so validation from `validated_type!` runs on decode.
Generated `CreateX` / `UpdateX` structs are deserialized directly from request
bodies, so validated fields are checked during deserialization.
