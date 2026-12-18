import { createEffect, createMemo, createSignal, Errored, For, Loading, Show } from "solid-js"

import { Front } from "~/front"
import { pad } from "~/layout"
import { getCompanies, getPrimer, type Primer } from "~/primer"
import { QuestionPage } from "~/question"
import { QuoteSlip } from "~/sources"
import { Status } from "~/status"

const asked = decodeURIComponent(location.pathname.slice(1))

/** The id of a question whose page is open, or of a section of the front page; empty at the top. */
const [page, setPage] = createSignal(location.hash.slice(1))
addEventListener("hashchange", () => {
  const to = location.hash.slice(1)
  setPage(to)
  if (/^\d*$/.test(to)) scrollTo(0, 0)
  else requestAnimationFrame(() => document.getElementById(to)?.scrollIntoView())
})

export function App() {
  return (
    <main class="px-5 pb-32 sm:px-10">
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
    <Show
      when={primer()}
      fallback={
        <Notice>
          {asked ? `No company called “${asked}” is followed.` : "No company is followed yet."}{" "}
          Add one with <code>dragonfly add</code>.
        </Notice>
      }
    >
      {p => (
        <>
          <Show when={companies().length > 1}>
            <nav aria-label="Companies" class="listing flex flex-wrap gap-x-5 pt-4">
              <For each={companies()}>
                {c => (
                  <a
                    href={`/${c.ticker ?? c.id}`}
                    aria-current={c.name === p().name ? "page" : undefined}
                    class="text-muted-foreground hover:text-foreground aria-[current=page]:font-semibold aria-[current=page]:text-foreground"
                  >
                    {c.name}
                  </a>
                )}
              </For>
            </nav>
          </Show>
          <PrimerView primer={p()} />
        </>
      )}
    </Show>
  )
}

function PrimerView(props: { primer: Primer }) {
  const questions = () => props.primer.questions
  const at = () => questions().findIndex(q => String(q.id) === page())
  return (
    <div class="mx-auto max-w-[73rem]">
      <div class="flex min-h-5 items-center justify-between gap-4 pt-6">
        <Show when={at() >= 0}>
          <nav aria-label="Breadcrumb" class="flex items-baseline gap-2 text-[0.8125rem]">
            <a
              href="#questions"
              class="font-semibold tracking-tight hover:underline hover:decoration-1 hover:underline-offset-4"
            >
              {props.primer.name}
            </a>
            <span aria-hidden="true" class="text-border">
              /
            </span>
            <span aria-current="page" class="text-muted-foreground tabular-nums">
              Question {pad(at() + 1)} of {pad(questions().length)}
            </span>
          </nav>
        </Show>
        <div class="ml-auto">
          <Status />
        </div>
      </div>
      <div class="pt-8 lg:pt-12">
        <Show when={at() >= 0} fallback={<Front primer={props.primer} />}>
          <Show when={questions()[at()]} keyed>
            {question => (
              <QuestionPage
                question={question}
                at={at()}
                questions={questions()}
                ledger={props.primer}
              />
            )}
          </Show>
        </Show>
      </div>
      <QuoteSlip />
    </div>
  )
}

function Notice(props: { children: any }) {
  return <p class="pt-24 text-lg">{props.children}</p>
}
