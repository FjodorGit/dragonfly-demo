import { createSignal, For, Show } from "solid-js"

import { ToggleGroup, ToggleGroupItem } from "~/components/ui/toggle-group"
import { Leaves, Opens, Repeated } from "~/marks"
import { byDocument, type Claim, date, type Ledger, sourceName } from "~/primer"

/** The documents a statement rests on; choosing one shows what it says, word for word. */
export function Sources(props: { ids: number[]; ledger: Ledger }) {
  const [open, setOpen] = createSignal<string[]>([])
  const documents = () => byDocument(props.ids, props.ledger.claims)
  const shown = () => documents().find(([c]) => c.url === open()[0])

  return (
    <div class="mt-1">
      <ToggleGroup
        aria-label="Sources"
        class="w-auto flex-wrap items-baseline gap-x-3 gap-y-0"
        value={open()}
        onValueChange={setOpen}
      >
        <For each={documents()}>
          {([claim]) => (
            <ToggleGroupItem
              value={claim.url}
              class="listing h-auto min-w-0 cursor-pointer items-baseline gap-1 px-0! py-1 text-left font-normal whitespace-normal text-muted-foreground hover:bg-transparent hover:text-foreground hover:underline hover:underline-offset-3 aria-pressed:bg-signal aria-pressed:text-foreground aria-pressed:shadow-[-0.25rem_0_var(--signal),0.25rem_0_var(--signal)]"
            >
              <Opens />
              {sourceName(claim)}
            </ToggleGroupItem>
          )}
        </For>
      </ToggleGroup>
      <Show when={shown()} keyed>
        {claims => <Quotes claims={claims} ledger={props.ledger} />}
      </Show>
    </div>
  )
}

export function Quotes(props: { claims: Claim[]; ledger: Ledger }) {
  const source = () => props.claims[0]
  return (
    <div class="mt-1 mb-3 bg-muted p-3 text-sm leading-snug">
      <For each={props.claims}>
        {claim => (
          <figure class="mb-3">
            <blockquote>“{claim.quote}”</blockquote>
            <figcaption class="listing mt-1 text-muted-foreground">
              According to {claim.attributed_to}
              <Repeated sites={props.ledger.facts[claim.fact]?.sites ?? 1} />
            </figcaption>
          </figure>
        )}
      </For>
      <p class="listing border-t pt-2">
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
    </div>
  )
}
