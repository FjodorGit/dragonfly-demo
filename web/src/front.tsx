import { For, Show } from "solid-js"

import { Activity } from "~/activity"
import { Business } from "~/business"
import { COLUMNS, pad, Section } from "~/layout"
import { amount, count, date, figure, lead, type Primer, type Question } from "~/primer"
import { Sources } from "~/sources"

/** The business first, then the questions, what changed below them; the figures in the margin. */
export function Front(props: { primer: Primer }) {
  const reading = () => props.primer.reading
  return (
    <>
      <header>
        <h1 class="text-5xl font-semibold tracking-[-0.035em]">{props.primer.name}</h1>
        <p class="listing mt-3 text-muted-foreground">
          <Show when={reading().newest}>{newest => `${date(newest())} · `}</Show>
          {count(reading().documents, "document")} from {count(reading().sites, "site")}
        </p>
      </header>

      <div class={COLUMNS}>
        <aside class="min-w-0 max-lg:mt-12 lg:sticky lg:top-8 lg:order-2 lg:self-start lg:pt-14">
          <Figures primer={props.primer} />
        </aside>
        <div class="min-w-0">
          <Section id="business" n={1} title="The business">
            <Business primer={props.primer} />
          </Section>

          <Section id="questions" n={2} title="The open questions">
            <ol class="rows">
              <For each={props.primer.questions}>{(q, i) => <Row question={q} n={i() + 1} />}</For>
            </ol>
          </Section>

          <Show when={props.primer.activity.length}>
            <section id="changes" aria-labelledby="changes-title" class="mt-20">
              <h2 id="changes-title" class="eyebrow text-muted-foreground">
                What changed
              </h2>
              <div class="mt-3">
                <Activity primer={props.primer} />
              </div>
            </section>
          </Show>
        </div>
      </div>
    </>
  )
}

/** The numbers worth keeping in view while reading. */
function Figures(props: { primer: Primer }) {
  const figures = () => props.primer.figures.filter(f => props.primer.claims[f.claim_id])
  return (
    <Show when={figures().length}>
      <ul class="grid gap-x-6 gap-y-7 sm:grid-cols-3 lg:grid-cols-1">
        <For each={figures()}>
          {f => (
            <li class="stat">
              <p class="stat-value text-[1.75rem]">{figure(props.primer.claims[f.claim_id], f.span)}</p>
              <p class="mt-2 text-sm leading-snug text-pretty" title={f.why}>
                {f.caption}
              </p>
              <Sources ids={[f.claim_id, ...(f.span?.claims ?? [])]} ledger={props.primer} />
            </li>
          )}
        </For>
      </ul>
    </Show>
  )
}

/** The question in small type, its answer as the headline. */
function Row(props: { question: Question; n: number }) {
  const q = () => props.question
  return (
    <li>
      <a href={`#${q().id}`} class="question-row numbered">
        <span>{pad(props.n)}</span>
        <div>
          <p class="text-sm leading-snug text-pretty text-muted-foreground">{q().text}</p>
          <p class="question-row-answer mt-1.5">
            <Show
              when={q().answer}
              fallback={<span class="text-muted-foreground">Not answered yet</span>}
            >
              {answer => lead(answer().conclusion.text)[0]}
            </Show>
          </p>
          <p class="listing mt-2 flex flex-wrap gap-x-4 text-muted-foreground">
            <span>{amount(q())}</span>
            <Show when={q().proposed}>
              <span>Added by the system</span>
            </Show>
            <span aria-hidden="true" class="ml-auto text-brand">
              →
            </span>
          </p>
        </div>
      </a>
    </li>
  )
}
