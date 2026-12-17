import { createSignal, For, Show } from "solid-js"

import { ToggleGroup, ToggleGroupItem } from "~/components/ui/toggle-group"
import { byDocument, type Claim, date, sourceName } from "~/primer"

/** The documents a statement rests on; choosing one shows what it says, word for word. */
export function Sources(props: { ids: number[]; claims: Record<string, Claim> }) {
  const [open, setOpen] = createSignal<string[]>([])
  const documents = () => byDocument(props.ids, props.claims)
  const shown = () => documents().find(([c]) => c.url === open()[0])

  return (
    <div class="mt-2">
      <ToggleGroup
        aria-label="Sources"
        class="w-auto flex-wrap items-baseline gap-x-4 gap-y-1"
        value={open()}
        onValueChange={setOpen}
      >
        <For each={documents()}>
          {([claim]) => (
            <ToggleGroupItem
              value={claim.url}
              class="h-auto min-w-0 px-0! py-1 text-left text-[0.8125rem] font-normal whitespace-normal text-muted-foreground underline decoration-border underline-offset-4 hover:bg-transparent hover:text-foreground hover:decoration-foreground aria-pressed:bg-signal aria-pressed:text-foreground aria-pressed:no-underline aria-pressed:shadow-[-0.375rem_0_var(--signal),0.375rem_0_var(--signal)]"
            >
              {sourceName(claim)}
            </ToggleGroupItem>
          )}
        </For>
      </ToggleGroup>
      <Show when={shown()} keyed>
        {claims => <Quotes claims={claims} />}
      </Show>
    </div>
  )
}

function Quotes(props: { claims: Claim[] }) {
  const source = () => props.claims[0]
  return (
    <div class="mt-2 mb-4 bg-muted p-4 text-[0.875rem] leading-normal">
      <For each={props.claims}>
        {claim => (
          <figure class="mb-4">
            <blockquote>“{claim.quote}”</blockquote>
            <figcaption class="mt-1 text-muted-foreground">
              According to {claim.attributed_to}
            </figcaption>
          </figure>
        )}
      </For>
      <p class="border-t pt-3">
        <a
          class="underline underline-offset-4"
          href={/^https?:/.test(source().url) ? source().url : undefined}
          target="_blank"
          rel="noreferrer"
        >
          {source().title ?? source().url}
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
