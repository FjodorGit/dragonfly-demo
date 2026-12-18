import { createSignal, For, Show } from "solid-js"

import { Opens, Repeated } from "~/marks"
import { type Answer, amount, count, date, lead, type Ledger, type Point, type Question } from "~/primer"
import { Quoted, Sources } from "~/sources"

const FACTS_PER_PAGE = 6

/** Wide screens show the evidence beside the answer, so it starts open there. */
const wide = matchMedia("(width >= 64rem)").matches

export function QuestionPage(props: { question: Question; ledger: Ledger }) {
  return (
    <article class="question-page">
      <header class="question-header">
        <p class="question-meta">
          <span>
            {props.question.answer ? `Answered ${date(props.question.answer.at)}` : "Research in progress"}
          </span>
          <Show when={props.question.proposed}>
            <span>Proposed by the system</span>
          </Show>
        </p>
        <h1 class="headline question-title">{props.question.text}</h1>
      </header>
      <div class="question-main">
        <Show
          when={props.question.answer}
          fallback={
            <div class="question-summary">
              <p>No answer yet.</p>
              <Show when={props.question.reason}>
                <p class="mt-3 text-base text-muted-foreground">{props.question.reason}</p>
              </Show>
            </div>
          }
        >
          {answer => (
            <>
              <div>
                <p class="question-summary">{answer().conclusion.text}</p>
                <Sources ids={answer().conclusion.claim_ids} ledger={props.ledger} />
                <Show when={answer().partial}>
                  <p class="question-caveat">
                    Partial answer. Some points were omitted because their sources did not support them.
                  </p>
                </Show>
              </div>
              <Passages answer={answer()} ledger={props.ledger} />
            </>
          )}
        </Show>
      </div>
      <aside class="question-aside">
        <Show when={props.question.answer}>{answer => <Open answer={answer()} />}</Show>
        <Show when={props.question.facts.length}>
          <Facts question={props.question} ledger={props.ledger} />
        </Show>
      </aside>
    </article>
  )
}

function Passages(props: { answer: Answer; ledger: Ledger }) {
  const passages = () => props.answer.passages.filter(points => points.length)
  return (
    <Show when={passages().length}>
      <div class="question-passages">
        <For each={passages()}>
          {(points, i) => (
            <details class="question-disclosure question-passage" open={i() === 0}>
              <summary>
                <h3>{lead(points[0].text)[0]}</h3>
                <span class="disclosure-mark" aria-hidden="true" />
              </summary>
              <div class="question-passage-body">
                <Show when={lead(points[0].text)[1]}>
                  <p>{lead(points[0].text)[1]}</p>
                </Show>
                <Sources ids={points[0].claim_ids} ledger={props.ledger} />
                <For each={points.slice(1)}>
                  {point => <Paragraph point={point} ledger={props.ledger} />}
                </For>
              </div>
            </details>
          )}
        </For>
      </div>
    </Show>
  )
}

function Open(props: { answer: Answer }) {
  const missing = () => [
    ...props.answer.unanswered.map(text => `Unanswered: ${text}`),
    ...props.answer.gaps
  ]
  return (
    <Show when={missing().length}>
      <details class="question-disclosure question-minor" open={wide}>
        <summary>
          <span>Still open · {count(missing().length, "gap")} in the research</span>
          <span class="disclosure-mark" aria-hidden="true" />
        </summary>
        <ul class="question-gaps">
          <For each={missing()}>{gap => <li>{gap}</li>}</For>
        </ul>
      </details>
    </Show>
  )
}

function Paragraph(props: { point: Point; ledger: Ledger }) {
  return (
    <div class="mt-4">
      <p>{props.point.text}</p>
      <Sources ids={props.point.claim_ids} ledger={props.ledger} />
    </div>
  )
}

function Facts(props: { question: Question; ledger: Ledger }) {
  const [visible, setVisible] = createSignal(FACTS_PER_PAGE)
  const ids = () => props.question.facts.slice(0, visible())
  const remaining = () => props.question.facts.length - ids().length
  const repeated = () => props.question.facts.some(id => props.ledger.facts[id].sites > 1)
  return (
    <details class="question-disclosure question-minor" open={wide}>
      <summary>
        <span>Evidence · {amount(props.question)}</span>
        <span class="disclosure-mark" aria-hidden="true" />
      </summary>
      <div class="question-evidence">
        <p class="question-note mb-3">
          Select a fact to read the original quotes.
          {repeated() && " Most reported first; each stroke marks a reporting site."}
        </p>
        <ul class="question-facts">
          <For each={ids()}>
            {(id, i) => (
              <li>
                <Quoted
                  ids={props.ledger.facts[id].claim_ids}
                  ledger={props.ledger}
                  class="question-fact aria-expanded:bg-signal"
                >
                  <span class="question-number" aria-hidden="true">{String(i() + 1).padStart(2, "0")}</span>
                  <span>
                    {props.ledger.facts[id].statement}
                    <Repeated sites={props.ledger.facts[id].sites} />
                  </span>
                  <span class="text-muted-foreground"><Opens /></span>
                </Quoted>
              </li>
            )}
          </For>
        </ul>
        <div class="question-evidence-footer">
          <p class="question-note" role="status">
            {ids().length} of {props.question.facts.length} facts
          </p>
          <div class="flex flex-wrap gap-x-5 gap-y-2">
            <Show when={visible() > FACTS_PER_PAGE}>
              <button class="question-action" onClick={() => setVisible(FACTS_PER_PAGE)}>
                Show fewer
              </button>
            </Show>
            <Show when={remaining() > 0}>
              <button class="question-action" onClick={() => setVisible(visible() + FACTS_PER_PAGE)}>
                Show {Math.min(FACTS_PER_PAGE, remaining())} more <span aria-hidden="true">↓</span>
              </button>
            </Show>
          </div>
        </div>
      </div>
    </details>
  )
}
