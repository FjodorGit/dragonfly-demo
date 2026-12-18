import { createSignal, For, Show } from "solid-js"

import { pad } from "~/layout"
import { Opens, Repeated } from "~/marks"
import { type Answer, amount, count, date, lead, type Ledger, type Point, type Question } from "~/primer"
import { Quoted, Sources } from "~/sources"

const FACTS_PER_PAGE = 8

/** One question as a chapter: the answer, the argument for it, what is still unknown, and the
 *  evidence underneath. */
export function QuestionPage(props: {
  question: Question
  at: number
  questions: Question[]
  ledger: Ledger
}) {
  const q = () => props.question
  const n = () => props.at + 1
  return (
    <article class="max-w-[46rem]">
      <header>
        <p class="eyebrow text-muted-foreground">
          {q().answer ? `Answered ${date(q().answer!.at)}` : "Research in progress"}
          {q().facts.length > 0 && ` · ${amount(q())}`}
          {q().proposed && " · Added by the system"}
        </p>
        <p class="mt-4 text-lg leading-snug text-pretty text-muted-foreground">{q().text}</p>
        <Show when={q().proposed && q().reason}>
          <p class="listing mt-2 text-muted-foreground">{q().reason}</p>
        </Show>
      </header>

      <Show
        when={q().answer}
        fallback={
          <p class="action-title mt-6 text-muted-foreground">
            No answer yet.{q().reason && !q().proposed ? ` ${q().reason}` : ""}
          </p>
        }
      >
        {answer => <Body answer={answer()} question={q()} n={n()} ledger={props.ledger} />}
      </Show>

      <Show when={q().facts.length}>
        <section aria-labelledby="evidence" class="section">
          <h2 id="evidence" class="eyebrow text-muted-foreground">
            Evidence · {count(q().facts.length, "fact")} from {count(q().sites, "site")}
          </h2>
          <Facts question={q()} ledger={props.ledger} />
        </section>
      </Show>

      <Turns at={props.at} questions={props.questions} />
    </article>
  )
}

function Body(props: { answer: Answer; question: Question; n: number; ledger: Ledger }) {
  const conclusion = () => lead(props.answer.conclusion.text)
  const passages = () => props.answer.passages.filter(points => points.length)
  const missing = () => [...props.answer.unanswered, ...props.answer.gaps]
  return (
    <>
      <h1 class="action-title mt-6">{conclusion()[0]}</h1>
      <Show when={conclusion()[1]}>
        <p class="prose-lead mt-4">{conclusion()[1]}</p>
      </Show>
      <Sources ids={props.answer.conclusion.claim_ids} ledger={props.ledger} />
      <Show when={props.answer.partial}>
        <p class="listing mt-4 border-l-2 border-brand pl-3 text-muted-foreground">
          Partial answer. Some points were left out because their sources did not support them.
        </p>
      </Show>


      <Show when={passages().length}>
        <section aria-labelledby="argument" class="section">
          <h2 id="argument" class="eyebrow text-muted-foreground">The argument</h2>
          <ol class="mt-6 space-y-10">
            <For each={passages()}>
              {(points, i) => (
                <li class="numbered">
                  <span>
                    {props.n}.{i() + 1}
                  </span>
                  <Passage points={points} ledger={props.ledger} />
                </li>
              )}
            </For>
          </ol>
        </section>
      </Show>

      <Show when={missing().length}>
        <section aria-labelledby="unknown" class="section">
          <h2 id="unknown" class="eyebrow text-muted-foreground">What would change the view</h2>
          <ol class="rows mt-6">
            <For each={missing()}>
              {(gap, i) => (
                <li class="numbered py-3 text-[0.9375rem] leading-relaxed text-pretty">
                  <span>{pad(i() + 1)}</span>
                  <span>{gap}</span>
                </li>
              )}
            </For>
          </ol>
        </section>
      </Show>
    </>
  )
}

/** The first point is the claim the rest supports, so it is the heading. */
function Passage(props: { points: Point[]; ledger: Ledger }) {
  const head = () => lead(props.points[0].text)
  return (
    <div>
      <h3 class="text-lg leading-snug font-semibold tracking-tight text-pretty">{head()[0]}</h3>
      <Show when={head()[1]}>
        <p class="prose mt-2">{head()[1]}</p>
      </Show>
      <Sources ids={props.points[0].claim_ids} ledger={props.ledger} />
      <For each={props.points.slice(1)}>
        {point => (
          <div class="mt-4">
            <p class="prose">{point.text}</p>
            <Sources ids={point.claim_ids} ledger={props.ledger} />
          </div>
        )}
      </For>
    </div>
  )
}

function Facts(props: { question: Question; ledger: Ledger }) {
  const [visible, setVisible] = createSignal(FACTS_PER_PAGE)
  const ids = () => props.question.facts.slice(0, visible())
  const remaining = () => props.question.facts.length - ids().length
  return (
    <>
      <ul class="rows mt-4">
        <For each={ids()}>
          {(id, i) => (
            <li>
              <Quoted
                ids={props.ledger.facts[id].claim_ids}
                ledger={props.ledger}
                class="numbered w-full py-3 text-sm leading-relaxed aria-expanded:bg-signal"
              >
                <span>{pad(i() + 1)}</span>
                <span class="flex items-baseline justify-between gap-4">
                  <span>
                    {props.ledger.facts[id].statement}
                    <Repeated sites={props.ledger.facts[id].sites} />
                  </span>
                  <span class="text-muted-foreground">
                    <Opens />
                  </span>
                </span>
              </Quoted>
            </li>
          )}
        </For>
      </ul>
      <div class="mt-2 flex flex-wrap items-center justify-between gap-4">
        <p class="listing text-muted-foreground" role="status">
          {ids().length} of {props.question.facts.length} facts
        </p>
        <div class="flex gap-x-5">
          <Show when={visible() > FACTS_PER_PAGE}>
            <button class="text-button" onClick={() => setVisible(FACTS_PER_PAGE)}>
              Show fewer
            </button>
          </Show>
          <Show when={remaining() > 0}>
            <button class="text-button" onClick={() => setVisible(visible() + FACTS_PER_PAGE)}>
              Show {Math.min(FACTS_PER_PAGE, remaining())} more
            </button>
          </Show>
        </div>
      </div>
    </>
  )
}

/** Leads on to the next question, so the primer reads front to back. */
function Turns(props: { at: number; questions: Question[] }) {
  const prev = () => props.questions[props.at - 1]
  const next = () => props.questions[props.at + 1]
  return (
    <nav aria-label="More questions" class="section grid gap-6 sm:grid-cols-2">
      <div>
        <Show when={prev()}>
          {q => (
            <a href={`#${q().id}`} class="group block">
              <span class="eyebrow text-muted-foreground">
                <span aria-hidden="true">← </span>Question {pad(props.at)}
              </span>
              <span class="mt-2 block text-sm leading-snug text-pretty group-hover:underline">
                {q().text}
              </span>
            </a>
          )}
        </Show>
      </div>
      <div class="sm:text-right">
        <Show
          when={next()}
          fallback={
            <a href="#changes" class="group block">
              <span class="eyebrow text-brand">
                Back to the primer<span aria-hidden="true"> →</span>
              </span>
              <span class="mt-2 block text-sm leading-snug text-pretty group-hover:underline">
                What changed, and the business from its filings
              </span>
            </a>
          }
        >
          {q => (
            <a href={`#${q().id}`} class="group block">
              <span class="eyebrow text-brand">
                Question {pad(props.at + 2)}
                <span aria-hidden="true"> →</span>
              </span>
              <span class="mt-2 block text-sm leading-snug text-pretty group-hover:underline">
                {q().text}
              </span>
            </a>
          )}
        </Show>
      </div>
    </nav>
  )
}
