import type { JSX } from "@solidjs/web"
import { createSignal, For, Show } from "solid-js"

import { date, formName, type Named, type Note, type Primer } from "~/primer"

/** The business as its own filings describe it: how it is organised and earns, whom it competes
 *  with, what could hurt it, and who runs it. */
export function Business(props: { primer: Primer }) {
  const named = (relation: Named["relation"]) =>
    props.primer.business.filter(n => n.relation === relation)
  const notes = (kind: Note["kind"]) => props.primer.notes.filter(n => n.kind === kind)
  return (
    <Show when={props.primer.business.length || props.primer.notes.length}>
      <details class="border-b border-foreground">
        <summary class="listing cursor-pointer list-none py-1.5 text-muted-foreground hover:text-foreground [&::-webkit-details-marker]:hidden">
          Segments, products, people, competition and risks from the filings{" "}
          <span aria-hidden="true">↓</span>
        </summary>
        <section
          aria-label="The business"
          class="ruled grid gap-x-10 border-t border-border sm:grid-cols-2 lg:grid-cols-4"
        >
          <Column name="Segments" items={named("segment")}>
            <ul class="space-y-2">
              <For each={named("segment")}>
                {n => (
                  <li title={n.quote}>
                    <p class="headline text-lg leading-tight">{n.name}</p>
                    <Show when={n.detail}>
                      <p class="text-sm leading-snug text-muted-foreground">{n.detail}</p>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </Column>
          <Column name="How it makes money" items={notes("revenue")} class="lg:col-span-2">
            <Notes notes={notes("revenue")} shown={4} />
          </Column>
          <Column name="Executives" items={named("executive")}>
            <More items={named("executive")} shown={6} as="ul" class="space-y-1 text-sm leading-snug">
              {n => (
                <li title={n.quote}>
                  {n.name}
                  <Show when={n.detail}>
                    <span class="text-muted-foreground">, {n.detail}</span>
                  </Show>
                </li>
              )}
            </More>
          </Column>
          <Column name="Competition" items={notes("competition")} class="lg:col-span-2">
            <Notes notes={notes("competition")} shown={4} />
          </Column>
          <Column name="Risks" items={notes("risk")} class="lg:col-span-2">
            <Notes notes={notes("risk")} shown={4} />
          </Column>
          <Column name="Products" items={named("product")} class="lg:col-span-2">
            <Names items={named("product")} shown={16} />
          </Column>
          <Column name="Partners" items={named("partner")}>
            <Names items={named("partner")} shown={8} />
          </Column>
          <Column name="Pay peer group" items={named("peer")}>
            <Names items={named("peer")} shown={16} />
          </Column>
        </section>
      </details>
    </Show>
  )
}

function Column(props: {
  name: string
  items: (Named | Note)[]
  class?: string
  children: JSX.Element
}) {
  return (
    <Show when={props.items.length}>
      <div class={`relative flex flex-col gap-2 py-4 ${props.class ?? ""}`}>
        <h2 class="listing text-muted-foreground">{props.name}</h2>
        {props.children}
        <Origin items={props.items} />
      </div>
    </Show>
  )
}

function Notes(props: { notes: Note[]; shown: number }) {
  return (
    <More items={props.notes} shown={props.shown} as="ul" class="space-y-1.5 text-sm leading-snug">
      {n => (
        <li>
          <span class="font-semibold">{n.subject}.</span> {n.quote}
        </li>
      )}
    </More>
  )
}

function Names(props: { items: Named[]; shown: number }) {
  return (
    <More items={props.items} shown={props.shown} as="p" class="text-sm leading-snug">
      {(n, last) => (
        <>
          <span title={n.quote}>{n.name}</span>
          {!last && <span class="text-muted-foreground"> · </span>}
        </>
      )}
    </More>
  )
}

/** The first few items, and a button for the rest. */
function More<T>(props: {
  items: T[]
  shown: number
  as: "ul" | "p"
  class: string
  children: (item: T, last: boolean) => JSX.Element
}) {
  const [all, setAll] = createSignal(false)
  const items = () => (all() ? props.items : props.items.slice(0, props.shown))
  const hidden = () => props.items.length - props.shown
  const list = () => (
    <For each={items()}>{(item, i) => props.children(item, i() === items().length - 1)}</For>
  )
  const toggle = () => (
    <Show when={hidden() > 0}>
      <button
        class="listing cursor-pointer self-start text-muted-foreground underline underline-offset-3 hover:text-foreground"
        onClick={() => setAll(!all())}
      >
        {all() ? "Fewer" : `${hidden()} more`}
      </button>
    </Show>
  )
  return (
    <>
      {props.as === "ul" ? <ul class={props.class}>{list()}</ul> : <p class={props.class}>{list()}</p>}
      {toggle()}
    </>
  )
}

/** The newest filing of each form the items come from. */
function Origin(props: { items: (Named | Note)[] }) {
  const newest = () => {
    const by = new Map<string, Named | Note>()
    for (const n of props.items) {
      const seen = by.get(n.form ?? "")
      if (n.url && (!seen || (n.published ?? "") > (seen.published ?? ""))) by.set(n.form ?? "", n)
    }
    return [...by.values()]
  }
  return (
    <p class="mt-auto flex flex-wrap gap-x-3 pt-1">
      <For each={newest()}>
        {n => (
          <a
            href={n.url!}
            target="_blank"
            rel="noreferrer"
            class="listing text-muted-foreground hover:text-foreground hover:underline"
          >
            {n.form ? formName(n.form) : "Filing"}
            {n.published && `, ${date(n.published)}`}
          </a>
        )}
      </For>
    </p>
  )
}
