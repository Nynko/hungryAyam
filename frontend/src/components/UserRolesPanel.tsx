import { createSignal, For, onMount, Show } from "solid-js";
import { currentUser } from "@/stores/authStore";
import type { ApiResponse } from "@bindings/ApiResponse";
import type { User } from "@bindings/User";
import type { UserRole } from "@bindings/UserRole";

const ROLES: UserRole[] = ["User", "Editor", "Admin"];

/**
 * Admin panel listing users, where an admin grants or removes the Editor and
 * Admin roles. Only registered (password) users can have a role; guests must
 * create an account first.
 */
export default function UserRolesPanel() {
  const [users, setUsers] = createSignal<User[]>([]);
  const [loading, setLoading] = createSignal(true);
  const [savingId, setSavingId] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  const registered = () => users().filter((u) => u.auth_method === "Password");

  onMount(async () => {
    try {
      const res = await fetch("/api/users");
      const json: ApiResponse<User[]> = await res.json();
      if (res.ok && json.success && json.data) {
        setUsers(json.data);
      } else {
        setError(json.error ?? "Failed to load users.");
      }
    } catch {
      setError("Failed to load users.");
    } finally {
      setLoading(false);
    }
  });

  const changeRole = async (user: User, role: UserRole) => {
    setSavingId(user.id);
    setError(null);
    try {
      const res = await fetch(`/api/admin/users/${user.id}/role`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ role }),
      });
      const json: ApiResponse<User> = await res.json();
      if (res.ok && json.success && json.data) {
        const updated = json.data;
        setUsers((prev) => prev.map((u) => (u.id === updated.id ? updated : u)));
      } else {
        setError(json.error ?? "Failed to change the role.");
      }
    } catch {
      setError("Failed to change the role.");
    } finally {
      setSavingId(null);
    }
  };

  return (
    <div class="box">
      <h2 class="title is-5">👥 Roles</h2>
      <p class="mb-3">
        Editors manage restaurants, menus and offers. Only registered users can
        have a role: guests must create an account first.
      </p>

      <Show when={error()}>
        <div class="notification is-danger is-light">{error()}</div>
      </Show>

      <Show when={!loading()} fallback={<progress class="progress is-small is-primary" max="100" />}>
        <Show when={registered().length > 0} fallback={<p class="has-text-grey">No registered users yet.</p>}>
          <table class="table is-fullwidth is-narrow">
            <thead>
              <tr>
                <th>Name</th>
                <th>Email</th>
                <th>Role</th>
              </tr>
            </thead>
            <tbody>
              <For each={registered()}>
                {(user) => (
                  <tr>
                    <td>{user.name}</td>
                    <td>{user.email}</td>
                    <td>
                      <div class="select is-small" classList={{ "is-loading": savingId() === user.id }}>
                        <select
                          value={user.role ?? "User"}
                          // An admin can't change their own role: no lock-out by mistake
                          disabled={savingId() !== null || user.id === currentUser()?.id}
                          onChange={(e) => changeRole(user, e.currentTarget.value as UserRole)}
                        >
                          <For each={ROLES}>{(role) => <option value={role}>{role}</option>}</For>
                        </select>
                      </div>
                    </td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </Show>
      </Show>
    </div>
  );
}
