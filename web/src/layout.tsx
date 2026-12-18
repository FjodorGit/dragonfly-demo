import type { JSX } from "@solidjs/web"

export const pad = (n: number) => String(n).padStart(2, "0")

/** The text column, and the margin beside it on wide screens. */
export const COLUMNS = "grid gap-x-12 gap-y-10 lg:grid-cols-[minmax(0,46rem)_minmax(0,15rem)] lg:justify-between"

/** A numbered part of the report. */
export function Section(props: {
  id: string
  n: number
  title: string
  children: JSX.Element
}) {
  return (
    <section id={props.id} aria-labelledby={`${props.id}-title`} class="section">
      <p class="eyebrow section-number">{pad(props.n)}</p>
      <h2 id={`${props.id}-title`} class="section-title">
        {props.title}
      </h2>
      <div class="mt-8">{props.children}</div>
    </section>
  )
}
