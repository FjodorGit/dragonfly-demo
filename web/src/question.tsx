import { createSignal, For, Show } from "solid-js"

import { AccordionContent, AccordionItem, AccordionTrigger } from "~/components/ui/accordion"
import { Opens, Repeated } from "~/marks"
import {
  type Answer,
  byDocument,
  count,
  date,
  type Fact,
  lead,
  type Ledger,
  type Point,
  type Question
} from "~/primer"
import { Quotes, Sources } from "~/sources"

const ROW = "grid gap-x-6 gap-y-3 md:grid-cols-9"
const HEADLINE = "headline text-xl leading-tight text-pretty"
const FACTS_AT_FIRST = 10

export function QuestionRow(props: { question: Question; ledger: Ledger }) {
  return (
    <Show
      when={props.question.answer || props.question.facts.length}
      fallback={
        <li class={`${ROW} border-t py-4 first:border-t-0 first:pt-0`}>
          <div class="md:col-span-4">
            <h2 class={`${HEADLINE} pl-4 font-medium`}>{props.question.text}</h2>
            <Origin question={props.question} />
          </div>
          <div class="md:col-span-5">
            <Summary question={props.question} />
          </div>
        </li>
      }
    >
      <AccordionItem
        value={String(props.question.id)}
        render={part => <li {...part} />}
        class="group/item border-t not-last:border-b-0 first:border-t-0"
      >
        <div class={`${ROW} py-4 group-first/item:pt-0`}>
          <div class="md:col-span-4">
            <AccordionTrigger
              class={`${HEADLINE} block cursor-pointer rounded-none border-0 p-0 pl-4 font-bold decoration-1 underline-offset-3 hover:underline focus-visible:ring-0 focus-visible:outline-2`}
            >
              <span class="absolute top-0 left-0">
                <Opens />
              </span>
              {props.question.text}
            </AccordionTrigger>
            <Origin question={props.question} />
          </div>
          <div class="md:col-span-5">
            <Summary question={props.question} />
          </div>
        </div>
        <AccordionContent class="h-auto pb-8">
          <Show when={props.question.answer}>
            {answer => <InFull answer={answer()} ledger={props.ledger} />}
          </Show>
          <Show when={props.question.facts.length}>
            <Facts question={props.question} ledger={props.ledger} />
          </Show>
        </AccordionContent>
      </AccordionItem>
    </Show>
  )
}

function Origin(props: { question: Question }) {
  return (
    <Show when={props.question.proposed}>
      <p class="listing mt-1 pl-4 text-muted-foreground">Question proposed by the system</p>
    </Show>
  )
}

function Summary(props: { question: Question }) {
  return (
    <>
      <Show
        when={props.question.answer}
        fallback={
          <p class="text-sm leading-snug text-pretty text-muted-foreground">
            No answer yet. {props.question.reason}
          </p>
        }
      >
        {answer => <p class="leading-snug text-pretty">{lead(answer().conclusion.text)[0]}</p>}
      </Show>
      <p class="listing mt-2 text-muted-foreground">
        {props.question.facts.length ? amount(props.question) : "Nothing found yet"}
      </p>
    </>
  )
}

const amount = (q: Question) => `${count(q.facts.length, "fact")} from ${count(q.sites, "site")}`

function InFull(props: { answer: Answer; ledger: Ledger }) {
  return (
    <>
      <div class={ROW}>
        <div class="md:col-span-5 md:col-start-5">
          <p class="text-sm leading-snug text-pretty">{lead(props.answer.conclusion.text)[1]}</p>
          <Sources ids={props.answer.conclusion.claim_ids} ledger={props.ledger} />
        </div>
      </div>
      <Show when={props.answer.passages.length}>
        <Part name="In detail" note={`Answered ${date(props.answer.at)}`}>
          <div class="space-y-7">
            <For each={props.answer.passages}>
              {points => <Passage points={points} ledger={props.ledger} />}
            </For>
          </div>
        </Part>
      </Show>
      <Part
        name="What we could not find"
        note={
          props.answer.partial &&
          "Some points were dropped because their sources did not bear them out."
        }
      >
        <ul class="space-y-3 text-sm leading-snug text-muted-foreground">
          <For each={props.answer.unanswered}>{text => <li>No answer yet to: {text}</li>}</For>
          <For
            each={props.answer.gaps}
            fallback={!props.answer.unanswered.length && <li>No gaps were named.</li>}
          >
            {gap => <li>{gap}</li>}
          </For>
        </ul>
      </Part>
    </>
  )
}

function Passage(props: { points: Point[]; ledger: Ledger }) {
  return (
    <div class="space-y-4">
      <For each={props.points}>
        {(point, i) => (
          <div>
            <p class="text-sm leading-snug text-pretty">
              <Show when={i() === 0} fallback={point.text}>
                <strong class="font-semibold">{lead(point.text)[0]}</strong> {lead(point.text)[1]}
              </Show>
            </p>
            <Sources ids={point.claim_ids} ledger={props.ledger} />
          </div>
        )}
      </For>
    </div>
  )
}

function Facts(props: { question: Question; ledger: Ledger }) {
  const [all, setAll] = createSignal(false)
  const ids = () => (all() ? props.question.facts : props.question.facts.slice(0, FACTS_AT_FIRST))
  const repeated = () => props.question.facts.some(id => props.ledger.facts[id].sites > 1)
  return (
    <Part
      name="The facts"
      note={
        <>
          {amount(props.question)}
          {repeated() && ", the most reported first. Each stroke after a fact is a site reporting it."}
        </>
      }
    >
      <ul>
        <For each={ids()}>
          {id => <FactRow fact={props.ledger.facts[id]} ledger={props.ledger} />}
        </For>
      </ul>
      <Show when={props.question.facts.length > FACTS_AT_FIRST}>
        <button
          aria-expanded={all() ? "true" : "false"}
          class="listing w-full cursor-pointer border-t py-2 pl-4 text-left font-semibold hover:underline hover:underline-offset-3"
          onClick={() => setAll(!all())}
        >
          {all() ? "Show fewer" : `Show all ${props.question.facts.length} facts`}
        </button>
      </Show>
    </Part>
  )
}

function FactRow(props: { fact: Fact; ledger: Ledger }) {
  const [open, setOpen] = createSignal(false)
  const documents = () => byDocument(props.fact.claim_ids, props.ledger.claims)
  return (
    <li class="border-t border-dotted first:border-t-0">
      <button
        aria-expanded={open() ? "true" : "false"}
        class="relative block w-full cursor-pointer py-1.5 pl-4 text-left text-sm leading-snug text-pretty hover:underline hover:decoration-1 hover:underline-offset-3"
        onClick={() => setOpen(!open())}
      >
        <span class="absolute left-0">
          <Opens />
        </span>
        {props.fact.statement}
        <Repeated sites={props.fact.sites} />
      </button>
      <Show when={open()}>
        <div class="pb-2 pl-4">
          <Show
            when={documents().length === 1}
            fallback={<Sources ids={props.fact.claim_ids} ledger={props.ledger} />}
          >
            <Quotes claims={documents()[0]} ledger={props.ledger} />
          </Show>
        </div>
      </Show>
    </li>
  )
}

function Part(props: { name: string; note: any; children: any }) {
  return (
    <section class={`${ROW} mt-6 border-t pt-3`}>
      <div class="pl-4 md:col-span-4">
        <h3 class="headline text-base leading-tight text-pretty">{props.name}</h3>
        <p class="listing mt-1 text-pretty text-muted-foreground">{props.note}</p>
      </div>
      <div class="md:col-span-5">{props.children}</div>
    </section>
  )
}
