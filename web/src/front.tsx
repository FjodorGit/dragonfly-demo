import { For, Show } from "solid-js"

import { Activity } from "~/activity"
import { Business } from "~/business"
import { Overview } from "~/overview"
import { amount, figure, lead, type Primer, type Question } from "~/primer"
import { Sources } from "~/sources"

/** Everything at a glance: the opening figures, and each question with its answer in a sentence. */
export function Front(props: { primer: Primer }) {
  const figures = () => props.primer.figures.filter(f => props.primer.claims[f.claim_id])
  return (
    <>
      <Overview primer={props.primer} />
      <Business primer={props.primer} />
      <div class="grid gap-y-6 pt-5 lg:grid-cols-4">
        <Show when={figures().length}>
          <section aria-label="Figures" class="max-lg:border-b max-lg:pb-5 lg:border-r lg:pr-5">
            <ul class="flex h-full flex-col justify-between gap-x-5 sm:max-lg:flex-row">
              <For each={figures()}>
                {f => (
                  <li class="flex-1 py-4 first:pt-0 last:pb-0 max-sm:not-first:border-t sm:max-lg:py-0 lg:not-first:border-t">
                    <p class="headline text-3xl leading-none tabular-nums">
                      {figure(props.primer.claims[f.claim_id], f.span)}
                    </p>
                    <p class="mt-1.5 text-sm leading-snug text-pretty">{f.caption}</p>
                    <p class="mt-1.5 text-sm leading-snug text-pretty text-muted-foreground">
                      {f.why}
                    </p>
                    <Sources ids={[f.claim_id, ...(f.span?.claims ?? [])]} ledger={props.primer} />
                  </li>
                )}
              </For>
            </ul>
          </section>
        </Show>
        <section
          aria-label="Open questions"
          class={figures().length ? "-mt-4 lg:col-span-3 lg:pl-5" : "-mt-4 lg:col-span-4"}
        >
          <ul class="ruled grid h-full gap-x-10 sm:grid-cols-2 lg:grid-cols-3">
            <For each={props.primer.questions}>{q => <Story question={q} />}</For>
          </ul>
        </section>
      </div>
      <Activity primer={props.primer} />
    </>
  )
}

/** Headline, answer and amount each share a line with those of the stories beside it. */
function Story(props: { question: Question }) {
  return (
    <li class="relative row-span-3 grid grid-rows-subgrid gap-y-2.5 pt-4 pb-5">
      <h2 class="headline text-xl leading-tight text-pretty">
        <a
          href={`#${props.question.id}`}
          class="decoration-1 underline-offset-3 after:absolute after:inset-0 hover:underline"
        >
          {props.question.text}
        </a>
      </h2>
      <p class="text-sm leading-snug">
        <Show
          when={props.question.answer}
          fallback={
            <span class="text-muted-foreground">No answer yet. {props.question.reason}</span>
          }
        >
          {answer => lead(answer().conclusion.text)[0]}
        </Show>
      </p>
      <p class="listing self-end text-muted-foreground">
        {amount(props.question)}
        {props.question.proposed && ". Proposed by the system"}
      </p>
    </li>
  )
}
