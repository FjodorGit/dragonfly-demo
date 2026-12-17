import { For, Show } from "solid-js"

/** Marks everything that opens in place; turns when its button is expanded or pressed. */
export const Opens = () => (
  <svg
    viewBox="0 0 8 8"
    aria-hidden="true"
    class="inline-block size-[0.5em] shrink-0 fill-current transition-transform duration-150 in-aria-expanded:rotate-90 in-aria-pressed:rotate-90"
  >
    <path d="M1 0 7.5 4 1 8Z" />
  </svg>
)

/** Marks a link that leaves the page; the joiner keeps it on the line of the last word. */
export const Leaves = () => (
  <span class="whitespace-nowrap">
    {"\u2060"}
    <svg
      viewBox="0 0 8 8"
      aria-hidden="true"
      class="ml-1 inline-block size-[0.55em] fill-none stroke-current stroke-[1.25]"
    >
      <path d="M1 7 7 1M2.5 1H7v4.5" />
    </svg>
  </span>
)

/** One stroke for each site that carries a fact; a fact on a single site has none. */
export const Repeated = (props: { sites: number }) => (
  <Show when={props.sites > 1}>
    <span class="whitespace-nowrap text-muted-foreground" title={`Reported by ${props.sites} sites`}>
      {"\u2060"}
      <svg
        viewBox={`0 0 ${props.sites * 3 - 2} 8`}
        aria-hidden="true"
        class="ml-1.5 inline-block h-[0.55em] w-auto fill-current"
      >
        <For each={Array.from({ length: props.sites }, (_, i) => i * 3)}>
          {x => <rect x={x} width="1" height="8" />}
        </For>
      </svg>
      <span class="sr-only">, reported by {props.sites} sites</span>
    </span>
  </Show>
)
