import { createEffect, createMemo, Errored, For, Loading, Show } from "solid-js"

import { Accordion } from "~/components/ui/accordion"
import { count, date, figure, getCompanies, getPrimer, type Primer } from "~/primer"
import { QuestionRow } from "~/question"
import { Sources } from "~/sources"

const asked = decodeURIComponent(location.pathname.slice(1))

export function App() {
  return (
    <main class="mx-auto max-w-[92rem] px-4 pb-20 sm:px-8">
      <Errored
        fallback={(_, retry) => (
          <Notice>
            The primer could not be loaded. Check that <code>dragonfly serve</code> is running, then{" "}
            <button class="cursor-pointer underline underline-offset-4" onClick={retry}>
              try again
            </button>
            .
          </Notice>
        )}
      >
        <Loading fallback={<Notice>Loading</Notice>}>
          <Page />
        </Loading>
      </Errored>
    </main>
  )
}

function Page() {
  const companies = createMemo(() => getCompanies())
  const primer = createMemo(async () => {
    const company = asked || companies()[0]?.id.toString()
    return company ? await getPrimer(company) : null
  })
  createEffect(
    () => primer()?.name,
    name => {
      if (name) document.title = `${name} primer`
    }
  )
  return (
    <>
      <Show when={companies().length > 1}>
        <nav aria-label="Companies" class="flex flex-wrap gap-x-6 gap-y-1 listing pt-4">
          <For each={companies()}>
            {c => (
              <a
                href={`/${c.ticker ?? c.id}`}
                aria-current={c.name === primer()?.name ? "page" : undefined}
                class="text-muted-foreground hover:text-foreground aria-[current=page]:text-foreground"
              >
                {c.name}
              </a>
            )}
          </For>
        </nav>
      </Show>
      <Show
        when={primer()}
        fallback={
          <Notice>
            {asked ? `No company called “${asked}” is followed.` : "No company is followed yet."} Add
            one with <code>dragonfly add</code>.
          </Notice>
        }
      >
        {p => <PrimerView primer={p()} />}
      </Show>
    </>
  )
}

function PrimerView(props: { primer: Primer }) {
  const reading = () => props.primer.reading
  return (
    <>
      <header class="pt-6">
        <h1 class="headline border-t-4 border-foreground pt-2 pb-1 text-5xl">{props.primer.name}</h1>
        <p class="listing flex flex-wrap justify-between gap-x-6 border-y border-foreground py-1">
          <span>{reading().newest ? `Read to ${date(reading().newest!)}` : "Nothing read yet"}</span>
          <span>{count(reading().documents, "document")}</span>
          <span>{count(reading().sites, "site")}</span>
          <span>{count(reading().claims, "claim")}</span>
        </p>
      </header>
      <div class="grid gap-y-5 pt-5 lg:grid-cols-12">
        <Show when={props.primer.figures.length}>
          <Figures primer={props.primer} />
        </Show>
        <section aria-label="Open questions" class={props.primer.figures.length ? "max-lg:border-t max-lg:border-foreground max-lg:pt-5 lg:col-span-9 lg:border-l lg:pl-6" : "lg:col-span-12"}>
          <Accordion multiple render={part => <ul {...part} />}>
            <For each={props.primer.questions}>
              {question => <QuestionRow question={question} ledger={props.primer} />}
            </For>
          </Accordion>
        </section>
      </div>
    </>
  )
}

function Figures(props: { primer: Primer }) {
  const claim = (id: number) => props.primer.claims[id]
  return (
    <section aria-label="Figures" class="lg:col-span-3 lg:pr-6">
      <ul class="grid gap-x-6 sm:grid-cols-3 lg:grid-cols-1">
        <For each={props.primer.figures.filter(f => claim(f.claim_id))}>
          {f => (
            <li class="py-3 first:pt-0 sm:max-lg:pt-0 max-sm:not-first:border-t lg:not-first:border-t">
              <p class="headline text-2xl leading-tight tabular-nums">{figure(claim(f.claim_id))}</p>
              <p class="text-sm leading-snug text-pretty">{f.caption}</p>
              <p class="mt-1.5 text-sm leading-snug text-pretty text-muted-foreground">{f.why}</p>
              <Sources ids={[f.claim_id]} ledger={props.primer} />
            </li>
          )}
        </For>
      </ul>
    </section>
  )
}

function Notice(props: { children: any }) {
  return <p class="pt-24 text-lg">{props.children}</p>
}
