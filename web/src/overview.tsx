import { For, Show } from "solid-js"

import { date, formName, type Primer } from "~/primer"
import { Sources } from "~/sources"

/** What matters most about the business right now, with what it rests on. */
export function Overview(props: { primer: Primer }) {
  const sentences = () => props.primer.overview
  const claimIds = () => [...new Set(sentences().flatMap(s => s.claim_ids))]
  const filings = () => {
    const seen = new Map<string, Primer["overview"][number]["filings"][number]>()
    for (const f of sentences().flatMap(s => s.filings)) seen.set(f.url, f)
    return [...seen.values()]
  }
  return (
    <Show when={sentences().length}>
      <section aria-label="Overview" class="max-w-[64rem] pt-4 pb-3">
        <p class="text-lg leading-snug text-pretty lg:text-xl">
          {sentences().map(s => s.text).join(" ")}
        </p>
        <div class="flex flex-wrap items-baseline gap-x-3">
          <Sources ids={claimIds()} ledger={props.primer} />
          <For each={filings()}>
            {f => (
              <a
                href={f.url}
                target="_blank"
                rel="noreferrer"
                class="listing text-muted-foreground hover:text-foreground hover:underline"
              >
                {f.form ? formName(f.form) : "Filing"}
                {f.published && `, ${date(f.published)}`}
              </a>
            )}
          </For>
        </div>
      </section>
    </Show>
  )
}
