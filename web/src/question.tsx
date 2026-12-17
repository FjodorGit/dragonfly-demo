import { createSignal, For, Show } from "solid-js"

import { Opens, Repeated } from "~/marks"
import { type Answer, amount, date, lead, type Ledger, type Point, type Question } from "~/primer"
import { Quoted, Sources } from "~/sources"

const COLUMNS = "gap-x-10 [column-rule:1px_solid_var(--border)] sm:columns-2 lg:columns-4"
const FACTS_AT_FIRST = 40

/** One question on a page of its own, its text set in columns of equal length. */
export function QuestionPage(props: { question: Question; ledger: Ledger }) {
  return (
    <article>
      <header class="grid gap-x-10 gap-y-4 pt-5 pb-6 lg:grid-cols-2">
        <div>
          <h1 class="headline text-3xl leading-[1.1] text-balance lg:text-4xl">{props.question.text}</h1>
          <Show when={props.question.proposed}>
            <p class="listing mt-2 text-muted-foreground">Question proposed by the system</p>
          </Show>
        </div>
        <Show
          when={props.question.answer}
          fallback={
            <p class="leading-snug text-pretty text-muted-foreground">
              No answer yet. {props.question.reason}
            </p>
          }
        >
          {answer => (
            <div>
              <p class="leading-snug text-pretty">{answer().conclusion.text}</p>
              <Sources ids={answer().conclusion.claim_ids} ledger={props.ledger} />
            </div>
          )}
        </Show>
      </header>
      <Show when={props.question.answer}>
        {answer => <InFull answer={answer()} ledger={props.ledger} />}
      </Show>
      <Show when={props.question.facts.length}>
        <Facts question={props.question} ledger={props.ledger} />
      </Show>
    </article>
  )
}

function InFull(props: { answer: Answer; ledger: Ledger }) {
  const missing = () => [
    ...props.answer.unanswered.map(text => `No answer yet to: ${text}`),
    ...props.answer.gaps
  ]
  return (
    <Section name="In detail" note={`Answered ${date(props.answer.at)}`}>
      <div class={`${COLUMNS} text-sm leading-snug [orphans:2] [widows:2]`}>
        <For each={props.answer.passages}>
          {points => (
            <For each={points}>
              {(point, i) => <Paragraph point={point} opens={i() === 0} ledger={props.ledger} />}
            </For>
          )}
        </For>
        <h3 class="headline mb-1.5 break-after-avoid border-t border-foreground pt-1.5 text-base leading-tight">
          What we could not find
        </h3>
        <ul class="space-y-2 text-muted-foreground">
          <For each={missing()} fallback={<li>No gaps were named.</li>}>
            {gap => <li>{gap}</li>}
          </For>
        </ul>
        <Show when={props.answer.partial}>
          <p class="listing mt-2 text-muted-foreground">
            Some points were dropped because their sources did not bear them out.
          </p>
        </Show>
      </div>
    </Section>
  )
}

/** The first of a passage opens in bold. */
function Paragraph(props: { point: Point; opens: boolean; ledger: Ledger }) {
  return (
    <div class="pb-4">
      <p>
        <Show when={props.opens} fallback={props.point.text}>
          <strong class="font-semibold">{lead(props.point.text)[0]}</strong> {lead(props.point.text)[1]}
        </Show>
      </p>
      <Sources ids={props.point.claim_ids} ledger={props.ledger} />
    </div>
  )
}

function Facts(props: { question: Question; ledger: Ledger }) {
  const [all, setAll] = createSignal(false)
  const ids = () => (all() ? props.question.facts : props.question.facts.slice(0, FACTS_AT_FIRST))
  const repeated = () => props.question.facts.some(id => props.ledger.facts[id].sites > 1)
  return (
    <Section
      name="The facts"
      note={`${amount(props.question)}${
        repeated() ? ", the most reported first. Each stroke is a site reporting it" : ""
      }`}
    >
      <ul class={COLUMNS}>
        <For each={ids()}>
          {id => (
            <li class="break-inside-avoid border-b border-dotted">
              <Quoted
                ids={props.ledger.facts[id].claim_ids}
                ledger={props.ledger}
                class="listing relative block w-full py-1 pl-3 text-pretty aria-expanded:bg-signal"
              >
                <span class="absolute left-0">
                  <Opens />
                </span>
                {props.ledger.facts[id].statement}
                <Repeated sites={props.ledger.facts[id].sites} />
              </Quoted>
            </li>
          )}
        </For>
      </ul>
      <Show when={props.question.facts.length > FACTS_AT_FIRST}>
        <button
          aria-expanded={all() ? "true" : "false"}
          class="listing mt-3 cursor-pointer font-semibold hover:underline hover:underline-offset-3"
          onClick={() => setAll(!all())}
        >
          <Opens /> {all() ? "Show fewer" : `Show all ${props.question.facts.length} facts`}
        </button>
      </Show>
    </Section>
  )
}

function Section(props: { name: string; note: string; children: any }) {
  return (
    <section class="mb-8">
      <div class="mb-3 flex flex-wrap items-baseline justify-between gap-x-6 border-y border-foreground py-1">
        <h2 class="headline text-base leading-tight">{props.name}</h2>
        <p class="listing text-muted-foreground">{props.note}</p>
      </div>
      {props.children}
    </section>
  )
}
