import { createEffect, createMemo, Errored, For, Loading, Show } from "solid-js"

import { Accordion } from "~/components/ui/accordion"
import { count, date, figure, getCompanies, getPrimer, type Primer } from "~/primer"
import { QuestionRow } from "~/question"
import { Sources } from "~/sources"

const asked = decodeURIComponent(location.pathname.slice(1))

export function App() {
  return (
    <main class="mx-auto max-w-[84rem] px-5 pb-24 sm:px-10">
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
        <nav aria-label="Companies" class="flex flex-wrap gap-x-6 gap-y-1 pt-6 text-[0.8125rem]">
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
      <header class="flex flex-wrap items-baseline justify-between gap-x-8 gap-y-2 pt-8 pb-5">
        <h1 class="text-3xl font-medium tracking-tight">{props.primer.name}</h1>
        <p class="text-[0.8125rem] text-muted-foreground">
          {count(reading().claims, "claim")} read from {count(reading().documents, "document")}
          {reading().newest && `, last on ${date(reading().newest!)}`}
        </p>
      </header>
      <Headline primer={props.primer} />
      <Accordion multiple render={part => <ul {...part} />}>
        <For each={props.primer.questions}>
          {question => <QuestionRow question={question} claims={props.primer.claims} />}
        </For>
      </Accordion>
    </>
  )
}

function Headline(props: { primer: Primer }) {
  const shown = () => {
    const pick = props.primer.headline
    const claim = pick && props.primer.claims[pick.claim_id]
    return pick && claim ? { pick, figure: figure(claim) } : null
  }
  return (
    <Show when={shown()}>
      {s => (
        <section class="grid items-end gap-x-8 gap-y-5 border-t pt-14 pb-16 lg:grid-cols-12">
          <p class="flex flex-wrap items-baseline gap-x-4 lg:col-span-8">
            <span class="text-[clamp(5rem,16vw,13.5rem)] leading-[0.8] font-medium tracking-[-0.035em]">
              {s().figure[0]}
            </span>
            <span class="text-[clamp(1.5rem,3vw,2.5rem)] tracking-tight">{s().figure[1]}</span>
          </p>
          <div class="lg:col-span-4">
            <p class="text-lg leading-snug font-medium text-pretty">{s().pick.caption}</p>
            <p class="mt-2 text-[0.9375rem] leading-normal text-pretty text-muted-foreground">
              {s().pick.why}
            </p>
            <Sources ids={[s().pick.claim_id]} claims={props.primer.claims} />
          </div>
        </section>
      )}
    </Show>
  )
}

function Notice(props: { children: any }) {
  return <p class="pt-24 text-lg">{props.children}</p>
}
