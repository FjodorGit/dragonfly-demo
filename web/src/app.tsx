import { createEffect, createMemo, createSignal, Errored, For, Loading, Show } from "solid-js"

import { Front } from "~/front"
import { ago, count, date, getCompanies, getPrimer, type Primer } from "~/primer"
import { QuestionPage } from "~/question"
import { QuoteSlip } from "~/sources"

const asked = decodeURIComponent(location.pathname.slice(1))

/** The id of the question whose page is open; empty on the front page. */
const [page, setPage] = createSignal(location.hash.slice(1))
addEventListener("hashchange", () => {
  setPage(location.hash.slice(1))
  scrollTo(0, 0)
})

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
            {asked ? `No company called “${asked}” is followed.` : "No company is followed yet."}{" "}
            Add one with <code>dragonfly add</code>.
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
  const questions = () => props.primer.questions
  const at = () => questions().findIndex(q => String(q.id) === page())
  return (
    <>
      <Show
        when={at() >= 0}
        fallback={
          <>
            <header class="pt-6">
              <h1 class="headline border-t-4 border-foreground pt-2 pb-1 text-5xl">
                {props.primer.name}
              </h1>
              <p class="listing flex flex-wrap justify-between gap-x-6 border-y border-foreground py-1">
                <span>
                  {reading().newest ? `Read to ${date(reading().newest!)}` : "Nothing read yet"}
                </span>
                <span>{count(reading().documents, "document")}</span>
                <span>{count(reading().sites, "site")}</span>
                <span>{count(reading().claims, "claim")}</span>
                <Show when={props.primer.checked}>
                  {checked => <span title={date(checked())}>Checked {ago(checked())}</span>}
                </Show>
              </p>
            </header>
            <Front primer={props.primer} />
          </>
        }
      >
        <nav aria-label="Questions" class="question-nav">
          <a
            href="#"
            class="headline text-xl leading-tight hover:underline hover:underline-offset-3"
          >
            {props.primer.name}
          </a>
          <div class="question-nav-turns">
            <Turn to={questions()[at() - 1]?.id}>Previous</Turn>
            <span class="text-muted-foreground">
              Question {at() + 1} of {questions().length}
            </span>
            <Turn to={questions()[at() + 1]?.id}>Next</Turn>
          </div>
        </nav>
        <Show when={questions()[at()]} keyed>
          {question => <QuestionPage question={question} ledger={props.primer} />}
        </Show>
      </Show>
      <QuoteSlip />
    </>
  )
}

function Turn(props: { to: number | undefined; children: any }) {
  return (
    <Show
      when={props.to !== undefined}
      fallback={
        <span aria-disabled="true" class="text-muted-foreground">
          {props.children}
        </span>
      }
    >
      <a href={`#${props.to}`} class="font-semibold hover:underline hover:underline-offset-3">
        {props.children}
      </a>
    </Show>
  )
}

function Notice(props: { children: any }) {
  return <p class="pt-24 text-lg">{props.children}</p>
}
