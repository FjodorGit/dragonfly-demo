import { createSignal, For, Show } from "solid-js"

import { Leaves, Opens, Repeated } from "~/marks"
import { byDocument, type Claim, date, type Ledger, sourceName } from "~/primer"

const SLIP = "slip"

type Slip = { button: object; documents: Claim[][]; ledger: Ledger }
const [slip, setSlip] = createSignal<Slip | null>(null)

/** Lays the quotes of some claims over the page, beside the button. */
export function Quoted(props: { ids: number[]; ledger: Ledger; class: string; children: any }) {
  const button = {}
  const open = () => slip()?.button === button
  return (
    <button
      popovertarget={SLIP}
      popovertargetaction="show"
      aria-expanded={open() ? "true" : "false"}
      style={{ "anchor-name": open() ? "--source" : "none" }}
      class={`cursor-pointer text-left hover:underline hover:decoration-1 hover:underline-offset-3 ${props.class}`}
      onClick={e => {
        if (open()) {
          e.preventDefault()
          document.getElementById(SLIP)?.hidePopover()
        } else {
          setSlip({
            button,
            documents: byDocument(props.ids, props.ledger.claims),
            ledger: props.ledger
          })
        }
      }}
    >
      {props.children}
    </button>
  )
}

/** The documents a statement rests on; choosing one shows what it says, word for word. */
export function Sources(props: { ids: number[]; ledger: Ledger }) {
  const documents = () => byDocument(props.ids, props.ledger.claims)
  return (
    <Show when={documents().length}>
    <p class="mt-1 flex flex-wrap gap-x-3 break-inside-avoid break-before-avoid">
      <For each={documents()}>
        {claims => (
          <Quoted
            ids={claims.map(c => c.id)}
            ledger={props.ledger}
            class="listing py-0.5 text-muted-foreground hover:text-foreground aria-expanded:bg-signal aria-expanded:text-foreground aria-expanded:shadow-[-0.25rem_0_var(--signal),0.25rem_0_var(--signal)]"
          >
            <Opens /> {sourceName(claims[0])}
          </Quoted>
        )}
      </For>
    </p>
    </Show>
  )
}

/** The one slip on the page; every `Quoted` button fills and places it. */
export function QuoteSlip() {
  return (
    <div
      id={SLIP}
      popover="auto"
      aria-label="Quotes"
      class="slip border border-foreground bg-muted p-3 text-sm leading-snug text-foreground"
      onToggle={e => {
        if (e.newState === "closed") setSlip(null)
      }}
    >
      <Show when={slip()} keyed>
        {s => (
          <For each={s.documents}>
            {claims => (
              <Document claims={claims} ledger={s.ledger} repeats={s.documents.length === 1} />
            )}
          </For>
        )}
      </Show>
    </div>
  )
}

/** `repeats` marks facts other sites report too; needless once their reports are listed. */
function Document(props: { claims: Claim[]; ledger: Ledger; repeats: boolean }) {
  const source = () => props.claims[0]
  return (
    <section class="not-first:mt-3 not-first:border-t not-first:border-foreground not-first:pt-3">
      <For each={props.claims}>
        {claim => (
          <figure class="mb-2">
            <blockquote>“{claim.quote}”</blockquote>
            <figcaption class="listing mt-1 text-muted-foreground">
              According to {claim.attributed_to}
              <Repeated sites={props.repeats ? (props.ledger.facts[claim.fact]?.sites ?? 1) : 1} />
            </figcaption>
          </figure>
        )}
      </For>
      <p class="listing">
        <a
          class="font-semibold hover:underline hover:underline-offset-3"
          href={/^https?:/.test(source().url) ? source().url : undefined}
          target="_blank"
          rel="noreferrer"
        >
          {source().title ?? source().url}
          <Leaves />
        </a>
        <span class="block text-muted-foreground">
          {[source().site, source().published && date(source().published!)]
            .filter(Boolean)
            .join(", ")}
        </span>
      </p>
    </section>
  )
}
