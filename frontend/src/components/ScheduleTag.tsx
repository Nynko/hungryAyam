/**
 * Small tag showing an availability schedule, e.g. "Wed only".
 * Uses an inline SVG icon rather than an emoji so it renders on every system.
 */
export default function ScheduleTag(props: { label: string; class?: string }) {
  return (
    <span
      class={`tag is-info is-light ${props.class ?? ""}`}
      style={{ "vertical-align": "middle", gap: "0.25rem" }}
      title="Availability schedule"
    >
      <svg
        width="12"
        height="12"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <rect x="3" y="5" width="18" height="16" rx="2" />
        <path d="M3 10h18M8 3v4M16 3v4" />
      </svg>
      <span>{props.label}</span>
    </span>
  );
}
