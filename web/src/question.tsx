import { For, Repeat, Show } from "solid-js"

import { AccordionContent, AccordionItem, AccordionTrigger } from "~/components/ui/accordion"
import { type Answer, type Claim, count, date, lead, type Point, type Question, type Strength } from "~/primer"
import { Sources } from "~/sources"

const GRID = "grid gap-x-8 lg:grid-cols-12"

export function QuestionRow(props: { question: Question; claims: Record<string, Claim> }) {
  return (
    <Show
      when={props.question.answer}
      fallback={
        <li class={`${GRID} gap-y-3 border-t py-8`}>
          <div class="lg:col-span-5">
            <h2 class="text-xl leading-snug font-medium text-pretty">{props.question.text}</h2>
            <Origin question={props.question} />
          </div>
          <div class="text-muted-foreground lg:col-span-7">
            <p>No answer yet.</p>
            <p class="mt-1 max-w-[62ch] text-pretty">{props.question.reason}</p>
          </div>
        </li>
      }
    >
      {answer => (
        <AccordionItem value={String(props.question.id)} render={part => <li {...part} />} class="border-t not-last:border-b-0">
          <div class={`${GRID} gap-y-5 pt-8 pb-8`}>
            <div class="lg:col-span-5">
              <AccordionTrigger class="block cursor-pointer rounded-none border-0 p-0 hover:no-underline focus-visible:ring-0 focus-visible:outline-2">
                <span class="block text-xl leading-snug font-medium text-pretty">
                  {props.question.text}
                </span>
                <span class="mt-4 flex items-center gap-2.5 text-[0.8125rem] font-normal text-muted-foreground group-hover/accordion-trigger:text-foreground">
                  <span class="size-4 rounded-full border-[1.5px] border-foreground group-aria-expanded/accordion-trigger:bg-signal" />
                  Evidence
                </span>
              </AccordionTrigger>
              <Origin question={props.question} />
            </div>
            <div class="lg:col-span-7">
              <p class="max-w-[62ch] text-lg leading-normal text-pretty">
                {lead(answer().balance.text)[0]}
              </p>
              <Show when={answer().strength}>
                {strength => (
                  <div class="mt-6 grid grid-cols-2 gap-x-8">
                    <Side name="Adds to the concern" strength={strength().supports} />
                    <Side name="Eases the concern" strength={strength().contradicts} />
                  </div>
                )}
              </Show>
            </div>
          </div>
          <AccordionContent class="h-auto pb-12">
            <Evidence answer={answer()} claims={props.claims} />
          </AccordionContent>
        </AccordionItem>
      )}
    </Show>
  )
}

function Origin(props: { question: Question }) {
  return (
    <Show when={props.question.proposed}>
      <p class="mt-3 text-[0.8125rem] text-muted-foreground">Question proposed by the system</p>
    </Show>
  )
}

/** One dot per cited claim, filled when it comes from a filing. */
function Side(props: { name: string; strength: Strength }) {
  return (
    <div>
      <h3 class="text-[0.8125rem] font-medium">{props.name}</h3>
      <div class="my-2.5 flex min-h-2.5 flex-wrap gap-1.5" aria-hidden="true">
        <Repeat count={props.strength.claims}>
          {i => (
            <span
              class={`size-2.5 rounded-full border-[1.5px] border-foreground ${i < props.strength.primary ? "bg-foreground" : ""}`}
            />
          )}
        </Repeat>
      </div>
      <p class="text-[0.8125rem] text-muted-foreground">
        {count(props.strength.claims, "claim")} from {count(props.strength.sites, "site")},{" "}
        {props.strength.primary || "none"} in filings
      </p>
    </div>
  )
}

function Evidence(props: { answer: Answer; claims: Record<string, Claim> }) {
  return (
    <div class={`${GRID} gap-y-10`}>
      <div class="order-last lg:order-first lg:col-span-5 lg:pr-12">
        <Show when={props.answer.gaps.length}>
          <h3 class="text-[0.8125rem] font-medium">What we could not find</h3>
          <ul class="mt-3 max-w-[52ch] space-y-3 text-[0.9375rem] leading-normal text-muted-foreground">
            <For each={props.answer.gaps}>{gap => <li>{gap}</li>}</For>
          </ul>
        </Show>
        <p class="mt-6 text-[0.8125rem] text-muted-foreground">
          Answered {date(props.answer.at)}.
          {props.answer.partial && " Some points were dropped because their sources did not bear them out."}
        </p>
      </div>
      <div class="lg:col-span-7">
        <p class="max-w-[62ch] text-base leading-normal text-pretty">
          {lead(props.answer.balance.text)[1]}
        </p>
        <Sources ids={props.answer.balance.claim_ids} claims={props.claims} />
        <div class="mt-8 grid gap-x-8 gap-y-10 sm:grid-cols-2">
          <Points name="Adds to the concern" points={props.answer.supports} claims={props.claims} />
          <Points name="Eases the concern" points={props.answer.contradicts} claims={props.claims} />
        </div>
      </div>
    </div>
  )
}

function Points(props: { name: string; points: Point[]; claims: Record<string, Claim> }) {
  return (
    <section>
      <h3 class="border-t border-foreground pt-2 text-[0.8125rem] font-medium">{props.name}</h3>
      <ul class="mt-4 space-y-6">
        <For each={props.points} fallback={<li class="text-muted-foreground">Nothing found.</li>}>
          {point => (
            <li>
              <p class="text-[0.9375rem] leading-normal text-pretty">{point.text}</p>
              <Sources ids={point.claim_ids} claims={props.claims} />
            </li>
          )}
        </For>
      </ul>
    </section>
  )
}
